mod git;
mod session;
mod ws;

use std::{
    io::Read,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result};
use ashpd::{
    Error as AshpdError,
    desktop::{ResponseError, file_chooser::SelectedFiles},
};
use axum::{
    Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use clap::Parser;
use serde_json::{Value, json};
use tokio::{net::TcpListener, process::Command};
use tower_http::services::ServeDir;
use url::Url;

use crate::{
    session::{SessionManager, ShellSpec},
    ws::{AppState, websocket_handler},
};

#[derive(Parser)]
#[command(about = "仅本机访问的浏览器终端")]
struct Args {
    #[arg(long, default_value = "127.0.0.1:3000")]
    listen: SocketAddr,
    #[arg(long, default_value = "frontend/dist")]
    web_root: PathBuf,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    if !args.listen.ip().is_loopback() {
        anyhow::bail!("安全限制：终端服务只能绑定本机回环地址");
    }

    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .context("HOME 未设置")?
        .canonicalize()
        .context("无法解析 HOME 目录")?;
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let sessions = Arc::new(SessionManager::new(ShellSpec {
        program: shell,
        home: home.clone(),
    }));

    let token = random_token()?;
    let token: Arc<str> = token.into();
    let state = AppState {
        token: Arc::clone(&token),
        sessions,
        home,
    };

    if !args.web_root.is_dir() {
        eprintln!(
            "提示：未找到前端构建目录 {}，请先在 frontend 中运行 npm run build",
            args.web_root.display()
        );
    }

    let app = Router::new()
        .route("/ws", get(websocket_handler))
        .route("/api/pick-folder", post(pick_folder))
        .route("/api/git", get(git::git_status))
        .route("/api/git/diff", get(git::git_diff))
        .route("/api/commit/file", get(git::git_commit_file))
        .route("/api/timeline", get(git_timeline))
        .route("/api/commit", get(git_commit))
        .fallback_service(ServeDir::new(&args.web_root).append_index_html_on_directories(true))
        .with_state(state);

    let listener = TcpListener::bind(args.listen).await?;
    let address = listener.local_addr()?;
    println!("本机终端：http://{address}");
    if ws::REQUIRE_PAIRING {
        println!("配对码：{token}");
    } else {
        println!("配对码校验已关闭");
    }

    tokio::select! {
        result = axum::serve(listener, app) => result?,
        _ = tokio::signal::ctrl_c() => {}
    }

    Ok(())
}

fn random_token() -> Result<String> {
    let mut bytes = [0u8; 24];
    std::fs::File::open("/dev/urandom")
        .context("无法读取系统随机源")?
        .read_exact(&mut bytes)
        .context("无法生成配对码")?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[derive(serde::Deserialize)]
struct PickFolderRequest {
    path: Option<PathBuf>,
}

pub(crate) fn authorized(headers: &HeaderMap, token: &str) -> bool {
    if !ws::REQUIRE_PAIRING {
        return true;
    }
    headers.get("x-pairing-code").and_then(|v| v.to_str().ok()) == Some(token)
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

    let start = request
        .path
        .and_then(|path| path.canonicalize().ok())
        .filter(|path| path.starts_with(&state.home) && path.is_dir())
        .unwrap_or_else(|| state.home.clone());

    let outcome = match open_portal_folder(&start).await {
        Ok(outcome) => outcome,
        Err(portal_error) => match open_command_folder(&start).await {
            Ok(outcome) => outcome,
            Err(command_error) => {
                return Err(api_error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    format!("系统未提供文件夹选择器：{portal_error}；{command_error}"),
                ));
            }
        },
    };

    let PickOutcome::Selected(path) = outcome else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let path = path
        .canonicalize()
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
) -> Result<Json<Value>, ApiError> {
    if !authorized(&headers, &state.token) {
        return Err(api_error(StatusCode::UNAUTHORIZED, "配对码无效"));
    }
    let path = query
        .path
        .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "缺少仓库路径"))?
        .canonicalize()
        .map_err(|_| api_error(StatusCode::NOT_FOUND, "目录不存在或无法访问"))?;
    if !path.starts_with(&state.home) || !path.is_dir() {
        return Err(api_error(StatusCode::FORBIDDEN, "只能访问主目录下的项目"));
    }
    let Some(path) = path.to_str() else {
        return Err(api_error(StatusCode::BAD_REQUEST, "仓库路径必须是 UTF-8"));
    };

    let skip = query.skip.unwrap_or(0).min(1_000_000);
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let scope = query.scope.as_deref().unwrap_or("current");
    if !matches!(scope, "current" | "all") {
        return Err(api_error(StatusCode::BAD_REQUEST, "不支持的时间线范围"));
    }

    let mut args = vec![
        "log".to_string(),
        "--topo-order".to_string(),
        format!("--skip={skip}"),
        format!("--max-count={}", limit + 1),
        "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%aI%x1f%D%x1f%B%x00".to_string(),
    ];
    if scope == "all" {
        args.insert(1, "--all".to_string());
    } else {
        let revision = resolve_timeline_revision(path, query.branch.as_deref())?;
        args.push(revision);
    }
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
        {
            return Ok(Json(json!({
                "commits": [],
                "hasMore": false,
                "skip": skip,
                "limit": limit,
                "scope": scope,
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
    let path = query
        .path
        .ok_or(StatusCode::BAD_REQUEST)?
        .canonicalize()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    if !path.starts_with(&state.home) || !path.is_dir() {
        return Err(StatusCode::FORBIDDEN);
    }
    let Some(path) = path.to_str() else {
        return Err(StatusCode::BAD_REQUEST);
    };
    let hash = query.hash.ok_or(StatusCode::BAD_REQUEST)?;
    if hash.len() < 4
        || hash.len() > 40
        || !hash.chars().all(|character| character.is_ascii_hexdigit())
    {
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
}
