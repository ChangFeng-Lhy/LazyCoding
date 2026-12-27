mod git;
mod session;
mod ws;

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result};
#[cfg(target_os = "linux")]
use ashpd::{
    Error as AshpdError,
    desktop::{ResponseError, file_chooser::SelectedFiles},
};
use axum::{
    Json, Router,
    body::Body,
    extract::{Query, RawQuery, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use clap::Parser;
use serde_json::{Value, json};
use tokio::{net::TcpListener, process::Command};
use tower_http::services::{ServeDir, ServeFile};
#[cfg(target_os = "linux")]
use url::Url;

use crate::{
    session::{SessionManager, ShellSpec},
    ws::{AppState, websocket_handler},
};
use url::form_urlencoded;

#[derive(Parser)]
#[command(about = "本机与局域网浏览器终端")]
struct Args {
    #[arg(long, conflicts_with = "lan")]
    listen: Option<SocketAddr>,
    #[arg(long, help = "显式开启局域网访问（HTTP 明文，仅限可信局域网）")]
    lan: bool,
    #[arg(long, default_value = "frontend/dist")]
    web_root: PathBuf,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let listen = args.listen.unwrap_or_else(|| {
        if args.lan {
            SocketAddr::from(([0, 0, 0, 0], 3000))
        } else {
            SocketAddr::from(([127, 0, 0, 1], 3000))
        }
    });
    if !ws::bind_is_allowed(listen.ip()) {
        anyhow::bail!("监听地址必须是回环地址、局域网地址或未指定地址");
    }

    let home = resolve_home()?;
    let shell = default_shell();
    let sessions = Arc::new(SessionManager::new(ShellSpec {
        program: shell,
        home: home.clone(),
    }));

    let token = random_token()?;
    let token: Arc<str> = token.into();
    let listener = TcpListener::bind(listen).await?;
    let address = listener.local_addr()?;
    let listen = address;
    let state = AppState {
        token: Arc::clone(&token),
        sessions,
        home,
        listen,
    };

    if !args.web_root.is_dir() {
        eprintln!(
            "提示：未找到前端构建目录 {}，请先在 frontend 中运行 npm run build",
            args.web_root.display()
        );
    }

    let app = build_router(state, &args.web_root);

    if listen.ip().is_loopback() {
        println!("本机工作台：http://{address}");
    } else {
        println!("局域网访问已开启（HTTP 明文，仅在可信局域网使用）");
        let addresses = lan_addresses(listen.ip());
        if addresses.is_empty() {
            println!(
                "未能枚举局域网地址，请确认本机网络接口后访问 http://<局域网地址>:{}/remote",
                address.port()
            );
        } else {
            for (interface, ip) in addresses {
                println!(
                    "远程终端（{interface}）：http://{}/remote",
                    SocketAddr::new(ip, address.port())
                );
            }
        }
    }
    println!("配对码：{token}");

    tokio::select! {
        result = axum::serve(listener, app) => result?,
        _ = tokio::signal::ctrl_c() => {}
    }

    Ok(())
}

fn build_router(state: ws::AppState, web_root: &Path) -> Router {
    Router::new()
        .route("/ws", get(websocket_handler))
        .route_service("/remote", ServeFile::new(web_root.join("index.html")))
        .route("/api/remote/info", get(remote_info))
        .route("/api/remote/sessions", get(remote_sessions))
        .route("/api/pick-folder", post(pick_folder))
        .route("/api/git", get(git::git_status))
        .route("/api/git/diff", get(git::git_diff))
        .route("/api/commit/file", get(git::git_commit_file))
        .route("/api/timeline", get(git_timeline))
        .route("/api/head", get(git::git_head))
        .route("/api/commit", get(git_commit))
        .fallback_service(ServeDir::new(web_root).append_index_html_on_directories(true))
        .route_layer(middleware::from_fn_with_state(state.clone(), request_guard))
        .with_state(state)
}

fn lan_addresses(bind_ip: std::net::IpAddr) -> Vec<(String, std::net::IpAddr)> {
    let mut addresses: Vec<_> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|interface| {
            let ip = interface.ip();
            let is_remote = !ip.is_loopback()
                && ws::bind_is_allowed(ip)
                && (bind_ip.is_unspecified() || ip == bind_ip);
            is_remote.then_some((interface.name, ip))
        })
        .collect();
    addresses.sort_by(|left, right| left.1.cmp(&right.1).then_with(|| left.0.cmp(&right.0)));
    addresses.dedup();
    addresses
}

async fn remote_sessions(
    State(state): State<ws::AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    if !authorized(&headers, &state.token) {
        return Err(api_error(StatusCode::UNAUTHORIZED, "配对码无效"));
    }
    let sessions: Vec<Value> = state
        .sessions
        .alive_sessions()
        .into_iter()
        .map(|session| {
            let directory = if session.cwd() == state.home {
                home_label().to_string()
            } else {
                session
                    .cwd()
                    .strip_prefix(&state.home)
                    .ok()
                    .and_then(Path::file_name)
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| home_label().to_string())
            };
            json!({
                "id": session.id(),
                "label": format!("终端 #{}", session.id()),
                "directory": directory,
                "status": "online",
            })
        })
        .collect();
    Ok(Json(json!({ "sessions": sessions })))
}

async fn remote_info(
    State(state): State<ws::AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    if !authorized(&headers, &state.token) {
        return Err(api_error(StatusCode::UNAUTHORIZED, "配对码无效"));
    }
    let lan_enabled = !state.listen.ip().is_loopback();
    let urls: Vec<Value> = if lan_enabled {
        lan_addresses(state.listen.ip())
            .into_iter()
            .map(|(interface, ip)| {
                json!({
                    "interface": interface,
                    "url": format!("http://{}/remote", SocketAddr::new(ip, state.listen.port())),
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    Ok(Json(json!({
        "lanEnabled": lan_enabled,
        "listenAddress": state.listen.to_string(),
        "port": state.listen.port(),
        "urls": urls,
        "transport": "HTTP 明文",
        "homePath": state.home.to_string_lossy(),
        "homeLabel": home_label(),
    })))
}

async fn request_guard(
    State(state): State<ws::AppState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    if !ws::request_host_allowed(request.headers(), &state) {
        return api_error(StatusCode::FORBIDDEN, "请求主机不受允许").into_response();
    }
    if let Some(origin) = request.headers().get(axum::http::header::ORIGIN)
        && !origin
            .to_str()
            .is_ok_and(|value| ws::origin_matches_host(value, request.headers(), &state))
    {
        return api_error(StatusCode::FORBIDDEN, "请求来源不受允许").into_response();
    }
    if (request.uri().path() == "/api" || request.uri().path().starts_with("/api/"))
        && !authorized(request.headers(), &state.token)
    {
        return api_error(StatusCode::UNAUTHORIZED, "配对码无效").into_response();
    }
    next.run(request).await
}

fn resolve_home() -> Result<PathBuf> {
    let candidates: &[&str] = if cfg!(windows) {
        &["USERPROFILE", "HOME"]
    } else {
        &["HOME"]
    };
    for key in candidates {
        if let Some(value) = std::env::var_os(key) {
            if let Ok(path) = dunce::canonicalize(PathBuf::from(value)) {
                return Ok(path);
            }
        }
    }
    anyhow::bail!("无法解析用户主目录（HOME / USERPROFILE）")
}

fn home_label() -> &'static str {
    if cfg!(windows) {
        "%USERPROFILE%"
    } else {
        "$HOME"
    }
}

fn default_shell() -> String {
    if cfg!(windows) {
        std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into())
    } else {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())
    }
}

fn random_token() -> Result<String> {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).context("无法生成配对码")?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[derive(serde::Deserialize)]
struct PickFolderRequest {
    path: Option<PathBuf>,
}

pub(crate) fn authorized(headers: &HeaderMap, token: &str) -> bool {
    headers
        .get("x-pairing-code")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|supplied| ws::token_matches(supplied, token))
}

enum PickOutcome {
    Selected(PathBuf),
    Cancelled,
}

async fn pick_folder(
    State(state): State<ws::AppState>,
    headers: HeaderMap,
    Json(request): Json<PickFolderRequest>,
) -> Result<Response, ApiError> {
    if !authorized(&headers, &state.token) {
        return Err(api_error(StatusCode::UNAUTHORIZED, "配对码无效"));
    }

    let start = picker_start_path(&state, request.path);

    let outcome = open_platform_folder(&start)
        .await
        .map_err(|message| api_error(StatusCode::SERVICE_UNAVAILABLE, message))?;

    let PickOutcome::Selected(path) = outcome else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let path = dunce::canonicalize(path)
        .map_err(|_| api_error(StatusCode::BAD_REQUEST, "所选文件夹无法访问"))?;
    if !path.starts_with(&state.home) || !path.is_dir() {
        return Err(api_error(StatusCode::FORBIDDEN, "只能选择主目录内的文件夹"));
    }
    let Some(path) = path.to_str() else {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "文件夹路径不是有效的 UTF-8",
        ));
    };
    Ok(Json(json!({ "path": path })).into_response())
}

fn picker_start_path(state: &AppState, requested: Option<PathBuf>) -> PathBuf {
    requested
        .filter(|path| !is_home_placeholder(path))
        .and_then(|path| dunce::canonicalize(path).ok())
        .filter(|path| path.starts_with(&state.home) && path.is_dir())
        .unwrap_or_else(|| state.home.clone())
}

fn is_home_placeholder(path: &Path) -> bool {
    let Some(value) = path.to_str() else {
        return false;
    };
    let value = value.trim_end_matches(['/', '\\']);
    value == "~"
        || value == "$HOME"
        || value.eq_ignore_ascii_case("%USERPROFILE%")
        || value.eq_ignore_ascii_case("%HOME%")
}

#[cfg(target_os = "linux")]
async fn open_platform_folder(start: &Path) -> Result<PickOutcome, String> {
    match open_portal_folder(start).await {
        Ok(outcome) => Ok(outcome),
        Err(portal_error) => match open_command_folder(start).await {
            Ok(outcome) => Ok(outcome),
            Err(command_error) => Err(format!(
                "系统未提供文件夹选择器：{portal_error}；{command_error}"
            )),
        },
    }
}

#[cfg(all(not(target_os = "linux"), not(target_os = "macos"), not(windows)))]
async fn open_platform_folder(start: &Path) -> Result<PickOutcome, String> {
    open_command_folder(start).await
}

#[cfg(target_os = "macos")]
async fn open_platform_folder(start: &Path) -> Result<PickOutcome, String> {
    open_macos_folder(start).await
}

#[cfg(windows)]
async fn open_platform_folder(start: &Path) -> Result<PickOutcome, String> {
    let start = start.to_string_lossy().replace('\'', "''");
    let script = format!(
        "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
         Add-Type -AssemblyName System.Windows.Forms; \
         $dialog = New-Object System.Windows.Forms.FolderBrowserDialog; \
         $dialog.Description = '选择文件夹'; \
         $dialog.ShowNewFolderButton = $true; \
         $dialog.SelectedPath = '{start}'; \
         if ($dialog.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ \
           [Console]::Out.Write($dialog.SelectedPath) \
         }}"
    );
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-STA", "-Command", &script])
        .output()
        .await
        .map_err(|error| format!("PowerShell 无法启动：{error}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!(
                "文件夹选择器退出状态 {}",
                output.status.code().unwrap_or(-1)
            )
        } else {
            format!("文件夹选择器：{detail}")
        });
    }
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if path.is_empty() {
        Ok(PickOutcome::Cancelled)
    } else {
        Ok(PickOutcome::Selected(PathBuf::from(path)))
    }
}

#[cfg(target_os = "macos")]
async fn open_macos_folder(start: &Path) -> Result<PickOutcome, String> {
    let Some(start) = start.to_str() else {
        return Err("起始文件夹路径不是有效的 UTF-8".to_string());
    };
    // 起始路径通过 argv 传入，避免路径中的引号、反斜杠或换行破坏 AppleScript 源码。
    let script = r#"
on run argv
  try
    set startPath to item 1 of argv
    set startFolder to POSIX file startPath as alias
    set chosenFolder to choose folder with prompt "选择文件夹" default location startFolder
    return POSIX path of chosenFolder
  on error number -128
    return ""
  end try
end run
"#;
    let output = Command::new("osascript")
        .args(["-e", script, "--"])
        .arg(start)
        .output()
        .await
        .map_err(|error| format!("无法启动 macOS 文件夹选择器：{error}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!(
                "macOS 文件夹选择器退出状态 {}",
                output.status.code().unwrap_or(-1)
            )
        } else {
            format!("macOS 文件夹选择器：{detail}")
        });
    }
    let path = String::from_utf8_lossy(&output.stdout);
    let path = path.trim_end_matches(['\r', '\n']);
    if path.is_empty() {
        Ok(PickOutcome::Cancelled)
    } else {
        Ok(PickOutcome::Selected(PathBuf::from(path)))
    }
}

#[cfg(target_os = "linux")]
async fn open_portal_folder(start: &Path) -> Result<PickOutcome, String> {
    let request = SelectedFiles::open_file()
        .title("选择文件夹")
        .accept_label("选择")
        .modal(true)
        .multiple(false)
        .directory(true)
        .current_folder(start)
        .map_err(|error| format!("XDG Portal 参数无效：{error}"))?
        .send()
        .await
        .map_err(|error| format!("XDG Portal 不可用：{error}"))?;

    let selected = match request.response() {
        Ok(selected) => selected,
        Err(AshpdError::Response(ResponseError::Cancelled | ResponseError::Other)) => {
            return Ok(PickOutcome::Cancelled);
        }
        Err(error) => return Err(format!("XDG Portal 返回失败：{error}")),
    };

    let Some(uri) = selected.uris().first() else {
        return Ok(PickOutcome::Cancelled);
    };
    let path = Url::parse(uri.as_str())
        .ok()
        .and_then(|url| url.to_file_path().ok())
        .ok_or_else(|| format!("无法解析所选路径：{uri}"))?;
    Ok(PickOutcome::Selected(path))
}

#[cfg(not(any(windows, target_os = "macos")))]
async fn open_command_folder(start: &Path) -> Result<PickOutcome, String> {
    let mut failures = Vec::new();

    match Command::new("zenity")
        .arg("--file-selection")
        .arg("--directory")
        .arg("--title=选择文件夹")
        .arg(format!("--filename={}/", start.display()))
        .output()
        .await
    {
        Ok(output) => return command_outcome("zenity", output),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            failures.push("zenity 未安装".to_string());
        }
        Err(error) => failures.push(format!("zenity 无法启动：{error}")),
    }

    match Command::new("kdialog")
        .arg("--getexistingdirectory")
        .arg(start)
        .arg("--title")
        .arg("选择文件夹")
        .output()
        .await
    {
        Ok(output) => return command_outcome("kdialog", output),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            failures.push("kdialog 未安装".to_string());
        }
        Err(error) => failures.push(format!("kdialog 无法启动：{error}")),
    }

    Err(failures.join("；"))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn command_outcome(name: &str, output: std::process::Output) -> Result<PickOutcome, String> {
    if output.status.success() {
        let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if path.is_empty() {
            return Err(format!("{name} 未返回文件夹路径"));
        }
        return Ok(PickOutcome::Selected(PathBuf::from(path)));
    }
    let code = output.status.code().unwrap_or(-1);
    if code == 1 {
        return Ok(PickOutcome::Cancelled);
    }
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(if detail.is_empty() {
        format!("{name} 退出状态 {code}")
    } else {
        format!("{name}：{detail}")
    })
}

#[derive(serde::Deserialize)]
struct TimelineQuery {
    path: Option<PathBuf>,
    skip: Option<usize>,
    limit: Option<usize>,
    scope: Option<String>,
    branch: Option<String>,
    #[serde(rename = "firstParent")]
    first_parent: Option<String>,
}

type ApiError = (StatusCode, Json<Value>);

fn api_error(status: StatusCode, message: impl Into<String>) -> ApiError {
    (status, Json(json!({ "error": message.into() })))
}

fn git_output_error(status: std::process::ExitStatus, stderr: &[u8], fallback: &str) -> ApiError {
    let detail = String::from_utf8_lossy(stderr).trim().to_string();
    api_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        if detail.is_empty() {
            format!("{fallback}（退出状态 {status}）")
        } else {
            format!("{fallback}：{detail}")
        },
    )
}

fn resolve_timeline_revision(path: &str, reference: Option<&str>) -> Result<String, ApiError> {
    let reference = reference
        .filter(|value| !value.is_empty())
        .unwrap_or("HEAD");
    if reference.starts_with('-')
        || reference
            .chars()
            .any(|character| character.is_control() || character == '\0')
    {
        return Err(api_error(StatusCode::BAD_REQUEST, "提交引用无效"));
    }
    let spec = format!("{reference}^{{commit}}");
    let output = git::run_git(
        std::path::Path::new(path),
        &["rev-parse", "--verify", "--quiet", &spec],
    )
    .map_err(|error| {
        api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("无法执行 git：{error}"),
        )
    })?;
    if !output.status.success() {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "当前分支或提交引用不存在",
        ));
    }
    let revision = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if revision.is_empty() {
        return Err(api_error(StatusCode::BAD_REQUEST, "无法解析提交引用"));
    }
    Ok(revision)
}

fn current_branch(path: &str) -> Option<String> {
    let output = git::run_git(
        std::path::Path::new(path),
        &["symbolic-ref", "--short", "-q", "HEAD"],
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!name.is_empty()).then_some(name)
}

fn parse_repeated_refs(raw: Option<&str>) -> Vec<String> {
    let mut refs: Vec<String> = raw
        .map(|raw| {
            form_urlencoded::parse(raw.as_bytes())
                .filter(|(key, _)| key == "ref")
                .map(|(_, value)| value.into_owned())
                .collect()
        })
        .unwrap_or_default();
    refs.retain(|value| !value.is_empty());
    refs.sort();
    refs.dedup();
    refs
}

struct TimelineSpec<'a> {
    scope: &'a str,
    first_parent: bool,
    skip: usize,
    limit: usize,
    revision: Option<&'a str>,
    refs: &'a [String],
    branch: Option<&'a str>,
}

fn timeline_decoration_args(scope: &str, refs: &[String], branch: Option<&str>) -> Vec<String> {
    let mut args = Vec::new();
    match scope {
        "custom" => {
            for item in refs {
                if item != "HEAD" {
                    args.push(format!("--decorate-refs={item}"));
                }
            }
        }
        "current" => {
            if let Some(branch) = branch {
                args.push(format!("--decorate-refs=refs/heads/{branch}"));
            }
        }
        "branches" => {
            args.push("--decorate-refs=refs/heads/*".to_string());
            args.push("--decorate-refs=refs/remotes/*".to_string());
            args.push("--decorate-refs-exclude=refs/remotes/*/HEAD".to_string());
        }
        _ => {}
    }
    args.push("--decorate-refs=HEAD".to_string());
    args
}

fn timeline_args(spec: TimelineSpec<'_>) -> Vec<String> {
    let mut args = vec![
        "log".to_string(),
        "--topo-order".to_string(),
        format!("--skip={}", spec.skip),
        format!("--max-count={}", spec.limit + 1),
        "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%aI%x1f%D%x1f%B%x00".to_string(),
    ];
    if spec.first_parent {
        args.push("--first-parent".to_string());
    }
    if spec.scope != "all" {
        args.extend(timeline_decoration_args(spec.scope, spec.refs, spec.branch));
    }
    match spec.scope {
        "branches" => {
            args.push("--branches".to_string());
            args.push("--remotes".to_string());
        }
        "all" => args.push("--all".to_string()),
        "current" => {
            if let Some(revision) = spec.revision {
                args.push(revision.to_string());
            }
        }
        "custom" => args.extend(spec.refs.iter().cloned()),
        _ => {}
    }
    args
}

fn parse_timeline_records(stdout: &[u8]) -> Result<Vec<Value>, String> {
    let mut commits = Vec::new();
    for record in stdout
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
    {
        let text = String::from_utf8_lossy(record);
        let text = text
            .trim_start_matches(['\n', '\r'])
            .trim_end_matches(['\n', '\r']);
        if text.is_empty() {
            continue;
        }
        let mut fields = text.splitn(7, '\x1f');
        let hash = fields.next().unwrap_or("").trim();
        if hash.is_empty() {
            return Err("Git 日志记录缺少提交哈希".to_string());
        }
        let parents: Vec<&str> = fields.next().unwrap_or("").split_whitespace().collect();
        let author = fields.next().unwrap_or("").trim();
        let email = fields.next().unwrap_or("").trim();
        let date = fields.next().unwrap_or("").trim();
        let decorations = fields.next().unwrap_or("");
        let message = fields
            .next()
            .ok_or_else(|| "Git 日志记录字段不足".to_string())?;
        let mut lines = message.lines();
        let subject = lines.next().unwrap_or("").trim();
        let body = lines.collect::<Vec<_>>().join("\n").trim().to_string();
        commits.push(json!({
            "hash": hash,
            "short": &hash[..hash.len().min(7)],
            "parents": parents,
            "subject": subject,
            "body": body,
            "author": author,
            "email": email,
            "date": date,
            "refs": parse_refs(decorations),
        }));
    }
    Ok(commits)
}

async fn git_timeline(
    State(state): State<ws::AppState>,
    headers: HeaderMap,
    Query(query): Query<TimelineQuery>,
    RawQuery(raw_query): RawQuery,
) -> Result<Json<Value>, ApiError> {
    if !authorized(&headers, &state.token) {
        return Err(api_error(StatusCode::UNAUTHORIZED, "配对码无效"));
    }
    let path = query
        .path
        .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "缺少仓库路径"))?;
    let path = dunce::canonicalize(path)
        .map_err(|_| api_error(StatusCode::NOT_FOUND, "目录不存在或无法访问"))?;
    if !path.starts_with(&state.home) || !path.is_dir() {
        return Err(api_error(StatusCode::FORBIDDEN, "只能访问主目录下的项目"));
    }
    let Some(path) = path.to_str() else {
        return Err(api_error(StatusCode::BAD_REQUEST, "仓库路径必须是 UTF-8"));
    };

    let skip = query.skip.unwrap_or(0).min(1_000_000);
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let first_parent = query
        .first_parent
        .as_deref()
        .is_some_and(|value| matches!(value, "1" | "true" | "yes" | "on"));
    let requested_refs = parse_repeated_refs(raw_query.as_deref());
    let mut scope = query.scope.as_deref().unwrap_or("current").to_string();
    if !requested_refs.is_empty() {
        scope = "custom".to_string();
    }
    if !matches!(scope.as_str(), "current" | "custom" | "branches" | "all") {
        return Err(api_error(StatusCode::BAD_REQUEST, "不支持的时间线范围"));
    }

    let mut refs = Vec::new();
    let mut ignored_refs = Vec::new();
    if scope == "custom" {
        if requested_refs.is_empty() {
            return Ok(Json(json!({
                "commits": [],
                "hasMore": false,
                "skip": skip,
                "limit": limit,
                "scope": scope,
                "refs": refs,
                "ignoredRefs": ignored_refs,
                "firstParent": first_parent,
            })));
        }
        let known = git::known_ref_names(std::path::Path::new(path));
        for item in &requested_refs {
            if item == "HEAD" || known.contains(item) {
                refs.push(item.clone());
            } else {
                ignored_refs.push(item.clone());
            }
        }
        if refs.is_empty() {
            return Ok(Json(json!({
                "commits": [],
                "hasMore": false,
                "skip": skip,
                "limit": limit,
                "scope": scope,
                "refs": refs,
                "ignoredRefs": ignored_refs,
                "firstParent": first_parent,
            })));
        }
    }

    let revision = if scope == "current" {
        Some(resolve_timeline_revision(path, query.branch.as_deref())?)
    } else {
        None
    };
    let branch = if scope == "current" {
        current_branch(path)
    } else {
        None
    };
    let args = timeline_args(TimelineSpec {
        scope: &scope,
        first_parent,
        skip,
        limit,
        revision: revision.as_deref(),
        refs: &refs,
        branch: branch.as_deref(),
    });
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = git::run_git(std::path::Path::new(path), &arg_refs).map_err(|error| {
        api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("无法执行 git log：{error}"),
        )
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
        if stderr.contains("does not have any commits yet")
            || stderr.contains("bad default revision")
            || stderr.contains("unknown revision")
            || stderr.contains("bad revision")
        {
            return Ok(Json(json!({
                "commits": [],
                "hasMore": false,
                "skip": skip,
                "limit": limit,
                "scope": scope,
                "refs": refs,
                "ignoredRefs": ignored_refs,
                "firstParent": first_parent,
            })));
        }
        return Err(git_output_error(
            output.status,
            &output.stderr,
            "无法读取提交历史",
        ));
    }

    let mut commits = parse_timeline_records(&output.stdout)
        .map_err(|message| api_error(StatusCode::INTERNAL_SERVER_ERROR, message))?;
    let has_more = commits.len() > limit;
    commits.truncate(limit);
    Ok(Json(json!({
        "commits": commits,
        "hasMore": has_more,
        "skip": skip,
        "limit": limit,
        "scope": scope,
        "refs": refs,
        "ignoredRefs": ignored_refs,
        "firstParent": first_parent,
    })))
}

fn parse_refs(raw: &str) -> Vec<Value> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split(", ")
        .filter_map(|item| {
            let item = item.trim();
            if item.is_empty() || item.ends_with("/HEAD") {
                return None;
            }
            let (kind, name) = if let Some(name) = item.strip_prefix("HEAD -> ") {
                ("head", name.strip_prefix("refs/heads/").unwrap_or(name))
            } else if item == "HEAD" {
                ("head", "HEAD")
            } else if let Some(name) = item.strip_prefix("tag: ") {
                ("tag", name.strip_prefix("refs/tags/").unwrap_or(name))
            } else if let Some(name) = item.strip_prefix("refs/heads/") {
                ("branch", name)
            } else if let Some(name) = item.strip_prefix("refs/remotes/") {
                ("remote", name)
            } else if item.contains('/') {
                ("remote", item)
            } else {
                ("branch", item)
            };
            Some(json!({ "kind": kind, "name": name }))
        })
        .collect()
}

#[derive(serde::Deserialize)]
struct CommitQuery {
    path: Option<PathBuf>,
    hash: Option<String>,
}

async fn git_commit(
    State(state): State<ws::AppState>,
    headers: HeaderMap,
    Query(query): Query<CommitQuery>,
) -> Result<Json<Value>, StatusCode> {
    if !authorized(&headers, &state.token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let path = query.path.ok_or(StatusCode::BAD_REQUEST)?;
    let path = dunce::canonicalize(path).map_err(|_| StatusCode::BAD_REQUEST)?;
    if !path.starts_with(&state.home) || !path.is_dir() {
        return Err(StatusCode::FORBIDDEN);
    }
    let Some(path) = path.to_str() else {
        return Err(StatusCode::BAD_REQUEST);
    };
    let hash = query.hash.ok_or(StatusCode::BAD_REQUEST)?;
    if !git::is_valid_commit_hash(&hash) {
        return Err(StatusCode::BAD_REQUEST);
    }

    let meta = git::run_git(
        std::path::Path::new(path),
        &[
            "show",
            "-s",
            "--date=iso-strict",
            "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%ad%x1f%s%x1f%b",
            &hash,
        ],
    )
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if !meta.status.success() {
        return Err(StatusCode::NOT_FOUND);
    }
    let meta_text = String::from_utf8_lossy(&meta.stdout);
    let mut fields = meta_text.splitn(7, '\x1f');
    let full_hash = fields.next().unwrap_or("").trim().to_string();
    let parents: Vec<String> = fields
        .next()
        .unwrap_or("")
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let author = fields.next().unwrap_or("").trim().to_string();
    let email = fields.next().unwrap_or("").trim().to_string();
    let date = fields.next().unwrap_or("").trim().to_string();
    let subject = fields.next().unwrap_or("").trim().to_string();
    let body = fields.next().unwrap_or("").trim().to_string();

    // 合并提交按第一父提交展示变更，与 VS Code Source Control Graph 保持一致。
    // 用 `-z` 读取重命名信息，避免路径含空格或特殊字符时解析错位。
    let first_parent = parents.first();
    let numstat = match first_parent {
        Some(parent) => git::run_git(
            std::path::Path::new(path),
            &["diff", "--numstat", "-z", "-M", parent, &hash, "--"],
        ),
        None => git::run_git(
            std::path::Path::new(path),
            &["show", "--format=", "--numstat", "-z", "-M", &hash, "--"],
        ),
    }
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let name_status = match first_parent {
        Some(parent) => git::run_git(
            std::path::Path::new(path),
            &["diff", "--name-status", "-z", "-M", parent, &hash, "--"],
        ),
        None => git::run_git(
            std::path::Path::new(path),
            &[
                "show",
                "--format=",
                "--name-status",
                "-z",
                "-M",
                &hash,
                "--",
            ],
        ),
    }
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if !numstat.status.success() || !name_status.status.success() {
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }
    let mut stats: Vec<(String, String, String)> = Vec::new();
    let mut stat_records = numstat
        .stdout
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty());
    while let Some(record) = stat_records.next() {
        let text = String::from_utf8_lossy(record);
        let mut parts = text.splitn(3, '\t');
        let Some(added) = parts.next() else { continue };
        let Some(deleted) = parts.next() else {
            continue;
        };
        let Some(first_path) = parts.next() else {
            continue;
        };
        if first_path.is_empty() {
            // 重命名：`added\tdeleted\t\0old\0new`
            let old_path = stat_records
                .next()
                .map(|value| String::from_utf8_lossy(value).to_string())
                .unwrap_or_default();
            let new_path = stat_records
                .next()
                .map(|value| String::from_utf8_lossy(value).to_string())
                .unwrap_or_default();
            stats.push((added.to_string(), deleted.to_string(), new_path));
            if !old_path.is_empty() {
                stats.push((added.to_string(), deleted.to_string(), old_path));
            }
        } else {
            stats.push((
                added.to_string(),
                deleted.to_string(),
                first_path.to_string(),
            ));
        }
    }

    let mut files: Vec<Value> = Vec::new();
    let mut status_records = name_status
        .stdout
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty());
    while let Some(status_record) = status_records.next() {
        let status_text = String::from_utf8_lossy(status_record).to_string();
        let kind = status_text.chars().next().unwrap_or('M');
        if kind == 'R' || kind == 'C' {
            let old_path = status_records
                .next()
                .map(|value| String::from_utf8_lossy(value).to_string())
                .unwrap_or_default();
            let new_path = status_records
                .next()
                .map(|value| String::from_utf8_lossy(value).to_string())
                .unwrap_or_default();
            let (added, deleted) = stats
                .iter()
                .find(|(_, _, path)| *path == new_path)
                .or_else(|| stats.iter().find(|(_, _, path)| *path == old_path))
                .map(|(added, deleted, _)| (added.clone(), deleted.clone()))
                .unwrap_or_default();
            files.push(json!({
                "path": new_path,
                "oldPath": old_path,
                "status": kind.to_string(),
                "label": if kind == 'R' { "重命名" } else { "新增" },
                "added": added,
                "deleted": deleted,
            }));
        } else {
            let file = status_records
                .next()
                .map(|value| String::from_utf8_lossy(value).to_string())
                .unwrap_or_default();
            let (added, deleted) = stats
                .iter()
                .find(|(_, _, path)| *path == file)
                .map(|(added, deleted, _)| (added.clone(), deleted.clone()))
                .unwrap_or_default();
            let label = match kind {
                'A' => "新增",
                'D' => "删除",
                'M' => "修改",
                'T' => "类型变更",
                _ => "修改",
            };
            files.push(json!({
                "path": file,
                "oldPath": null,
                "status": kind.to_string(),
                "label": label,
                "added": added,
                "deleted": deleted,
            }));
        }
    }

    Ok(Json(json!({
        "hash": full_hash,
        "short": &full_hash[..full_hash.len().min(7)],
        "parents": parents,
        "subject": subject,
        "body": body,
        "author": author,
        "email": email,
        "date": date,
        "files": files,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower::ServiceExt;

    fn test_state() -> ws::AppState {
        let home = dunce::canonicalize(std::env::temp_dir()).unwrap();
        ws::AppState {
            token: Arc::from("test-pairing-code"),
            sessions: Arc::new(SessionManager::new(ShellSpec {
                program: if cfg!(windows) { "cmd.exe" } else { "/bin/sh" }.into(),
                home: home.clone(),
            })),
            home,
            listen: "127.0.0.1:3000".parse().unwrap(),
        }
    }

    fn api_request(path: &str, method: axum::http::Method, token: Option<&str>) -> Request<Body> {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "127.0.0.1:3000");
        if let Some(token) = token {
            request = request.header("x-pairing-code", token);
        }
        request.body(Body::empty()).unwrap()
    }

    #[tokio::test]
    async fn every_sensitive_api_rejects_missing_or_invalid_pairing() {
        let app = build_router(test_state(), Path::new("frontend/dist"));
        let routes = [
            ("/api/remote/info", axum::http::Method::GET),
            ("/api/remote/sessions", axum::http::Method::GET),
            ("/api/pick-folder", axum::http::Method::POST),
            ("/api/git", axum::http::Method::GET),
            ("/api/git/diff", axum::http::Method::GET),
            ("/api/commit/file", axum::http::Method::GET),
            ("/api/timeline", axum::http::Method::GET),
            ("/api/head", axum::http::Method::GET),
            ("/api/commit", axum::http::Method::GET),
        ];
        for (path, method) in routes {
            for token in [None, Some("invalid-pairing-code")] {
                let response = app
                    .clone()
                    .oneshot(api_request(path, method.clone(), token))
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
            }
        }
    }

    #[tokio::test]
    async fn sensitive_apis_reject_an_origin_that_does_not_match_the_host() {
        let app = build_router(test_state(), Path::new("frontend/dist"));
        let request = Request::builder()
            .uri("/api/remote/info")
            .header("host", "127.0.0.1:3000")
            .header("origin", "http://attacker.example:3000")
            .header("x-pairing-code", "test-pairing-code")
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn remote_info_reports_the_resolved_system_home() {
        let state = test_state();
        let home = state.home.to_string_lossy().into_owned();
        let app = build_router(state, Path::new("frontend/dist"));
        let response = app
            .oneshot(api_request(
                "/api/remote/info",
                axum::http::Method::GET,
                Some("test-pairing-code"),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["homePath"], home);
        assert_eq!(value["homeLabel"], home_label());
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn paired_session_list_only_contains_live_sessions() {
        let state = test_state();
        let session = state.sessions.create(state.home.clone()).unwrap();
        let session_id = session.id();
        let sessions = Arc::clone(&state.sessions);
        let app = build_router(state, Path::new("frontend/dist"));
        let response = app
            .oneshot(api_request(
                "/api/remote/sessions",
                axum::http::Method::GET,
                Some("test-pairing-code"),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(value["sessions"][0]["id"], session_id);
        assert_eq!(value["sessions"][0]["directory"], home_label());
        session.end();
        assert!(sessions.alive_sessions().is_empty());
    }

    #[test]
    fn folder_picker_never_treats_home_placeholders_as_paths() {
        let state = test_state();
        for placeholder in ["$HOME", "$HOME/", "%USERPROFILE%", "%HOME%", "~"] {
            assert_eq!(
                picker_start_path(&state, Some(PathBuf::from(placeholder))),
                state.home,
                "{placeholder}"
            );
        }
        assert_eq!(
            picker_start_path(&state, Some(PathBuf::from("/path/that/does/not/exist"))),
            state.home
        );
        assert_eq!(
            home_label(),
            if cfg!(windows) {
                "%USERPROFILE%"
            } else {
                "$HOME"
            }
        );
    }

    #[test]
    fn parses_nul_delimited_timeline_records() {
        let stdout = b"abc1234\x1fparent1 parent2\x1fAlice\x1falice@example.com\x1f2026-01-01T00:00:00+08:00\x1fHEAD -> main, tag: v1\x1fSubject\n\nBody\n\x00\n";
        let commits = parse_timeline_records(stdout).unwrap();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0]["hash"], "abc1234");
        assert_eq!(commits[0]["subject"], "Subject");
        assert_eq!(commits[0]["body"], "Body");
        assert_eq!(commits[0]["parents"], json!(["parent1", "parent2"]));
        assert_eq!(commits[0]["refs"][0]["kind"], "head");
        assert_eq!(commits[0]["refs"][1]["kind"], "tag");
    }

    #[test]
    fn maps_full_and_short_ref_decorations() {
        let refs =
            parse_refs("HEAD -> refs/heads/main, refs/remotes/origin/main, tag: refs/tags/v2");
        assert_eq!(refs[0], json!({"kind": "head", "name": "main"}));
        assert_eq!(refs[1], json!({"kind": "remote", "name": "origin/main"}));
        assert_eq!(refs[2], json!({"kind": "tag", "name": "v2"}));
    }

    #[test]
    fn parses_repeated_ref_parameters() {
        let refs = parse_repeated_refs(Some(
            "ref=refs%2Fheads%2Fmain&ref=refs%2Fheads%2Ffeature&ref=refs%2Fheads%2Fmain&scope=custom",
        ));
        assert_eq!(refs, vec!["refs/heads/feature", "refs/heads/main"]);
        assert!(parse_repeated_refs(None).is_empty());
    }

    #[test]
    fn custom_timeline_args_filter_decorations_and_keep_first_parent() {
        let refs = vec!["refs/heads/main".to_string(), "refs/tags/v1".to_string()];
        let args = timeline_args(TimelineSpec {
            scope: "custom",
            first_parent: true,
            skip: 50,
            limit: 50,
            revision: None,
            refs: &refs,
            branch: None,
        });
        assert!(args.iter().any(|arg| arg == "--first-parent"));
        assert!(
            args.iter()
                .any(|arg| arg == "--decorate-refs=refs/heads/main")
        );
        assert!(args.iter().any(|arg| arg == "--decorate-refs=refs/tags/v1"));
        assert!(args.iter().any(|arg| arg == "--decorate-refs=HEAD"));
        assert!(args.iter().any(|arg| arg == "--skip=50"));
        assert!(args.iter().any(|arg| arg == "--max-count=51"));
        assert!(!args.iter().any(|arg| arg == "--all"));
    }

    #[test]
    fn all_branches_uses_branches_and_remotes_without_tags() {
        let args = timeline_args(TimelineSpec {
            scope: "branches",
            first_parent: false,
            skip: 0,
            limit: 50,
            revision: None,
            refs: &[],
            branch: None,
        });
        assert!(args.iter().any(|arg| arg == "--branches"));
        assert!(args.iter().any(|arg| arg == "--remotes"));
        assert!(!args.iter().any(|arg| arg == "--all"));
        assert!(
            args.iter()
                .any(|arg| arg == "--decorate-refs-exclude=refs/remotes/*/HEAD")
        );
        assert!(args.iter().any(|arg| arg == "--decorate-refs=HEAD"));
    }

    #[test]
    fn current_scope_only_decorates_the_current_branch() {
        let args = timeline_args(TimelineSpec {
            scope: "current",
            first_parent: false,
            skip: 0,
            limit: 50,
            revision: Some("abc123"),
            refs: &[],
            branch: Some("main"),
        });
        assert!(
            args.iter()
                .any(|arg| arg == "--decorate-refs=refs/heads/main")
        );
        assert!(args.iter().any(|arg| arg == "abc123"));
    }

    #[test]
    fn all_scope_keeps_all_decorations() {
        let args = timeline_args(TimelineSpec {
            scope: "all",
            first_parent: false,
            skip: 0,
            limit: 50,
            revision: None,
            refs: &[],
            branch: None,
        });
        assert!(args.iter().any(|arg| arg == "--all"));
        assert!(!args.iter().any(|arg| arg.starts_with("--decorate-refs")));
    }
}
