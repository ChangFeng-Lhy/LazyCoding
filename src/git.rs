use std::{
    io::Read,
    path::{Component, Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use crate::ws::AppState;

/// 单侧内容大小上限（512 KiB）：超过后不返回正文，避免把大文件整段送进浏览器。
const MAX_SIDE_BYTES: u64 = 512 * 1024;
/// 二进制探测读取的字节数。
const BINARY_PROBE_BYTES: usize = 8 * 1024;
/// 后台 Git 查询的最长等待时间，避免网络盘或异常仓库永久占住请求。
const GIT_TIMEOUT: Duration = Duration::from_secs(10);
/// Git 允许使用 4 位以上的缩写哈希；SHA-256 仓库的完整哈希长度是 64 位。
const MIN_COMMIT_HASH_LEN: usize = 4;
const MAX_COMMIT_HASH_LEN: usize = 64;

#[derive(serde::Deserialize)]
pub struct RepoQuery {
    pub path: Option<String>,
}

#[derive(serde::Deserialize)]
pub struct DiffQuery {
    pub path: Option<String>,
    pub file: Option<String>,
    pub scope: Option<String>,
    pub hash: Option<String>,
    #[serde(rename = "oldPath")]
    pub old_path: Option<String>,
}

struct Repo {
    root: PathBuf,
    has_head: bool,
    head_hash: Option<String>,
}

enum OpenRepoError {
    MissingPath,
    NotFound,
    Forbidden(&'static str),
    NotRepository,
    Git(String),
    Internal(String),
}

impl OpenRepoError {
    fn into_response(self) -> Response {
        match self {
            Self::MissingPath => api_error(StatusCode::BAD_REQUEST, "缺少仓库路径"),
            Self::NotFound => api_error(StatusCode::NOT_FOUND, "目录不存在或无法访问"),
            Self::Forbidden(message) => api_error(StatusCode::FORBIDDEN, message),
            Self::NotRepository => api_error(StatusCode::BAD_REQUEST, "该目录不是 Git 仓库"),
            Self::Git(message) => api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Git 仓库读取失败：{message}"),
            ),
            Self::Internal(message) => api_error(StatusCode::INTERNAL_SERVER_ERROR, message),
        }
    }
}

fn api_error(status: StatusCode, message: impl Into<String>) -> Response {
    let mut response = (
        status,
        Json(json!({
            "error": message.into(),
        })),
    )
        .into_response();
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

fn json_value(value: Value) -> Response {
    let mut response = Json(value).into_response();
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

fn require_auth(headers: &HeaderMap, state: &AppState) -> Result<(), Response> {
    if crate::authorized(headers, &state.token) {
        Ok(())
    } else {
        Err(api_error(StatusCode::UNAUTHORIZED, "配对码无效"))
    }
}

fn git_program() -> std::ffi::OsString {
    #[cfg(windows)]
    {
        if let Some(path) = std::env::var_os("PATH") {
            for entry in std::env::split_paths(&path) {
                if entry.as_os_str().is_empty() {
                    continue;
                }
                let candidate = entry.join("git.exe");
                if candidate.is_file() {
                    return candidate.into_os_string();
                }
            }
        }
        if let Some(program_files) = std::env::var_os("ProgramFiles") {
            let candidate = PathBuf::from(program_files)
                .join("Git")
                .join("cmd")
                .join("git.exe");
            if candidate.is_file() {
                return candidate.into_os_string();
            }
        }
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            let candidate = PathBuf::from(local_app_data)
                .join("Programs")
                .join("Git")
                .join("cmd")
                .join("git.exe");
            if candidate.is_file() {
                return candidate.into_os_string();
            }
        }
    }
    "git".into()
}

pub(crate) fn run_git(root: &Path, args: &[&str]) -> std::io::Result<Output> {
    let mut child = Command::new(git_program())
        .arg("-C")
        .arg(root)
        // 后台查询不取得可选的锁（例如刷新索引），也不应等待终端输入或运行钩子/编辑器。
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", ":")
        .args(["-c", "log.showSignature=false"])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("无法读取 git 标准输出"))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("无法读取 git 错误输出"))?;
    let stdout_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    });
    let stderr_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        bytes
    });

    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() >= GIT_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_reader.join();
            let _ = stderr_reader.join();
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("git 命令超过 {} 秒未完成", GIT_TIMEOUT.as_secs()),
            ));
        }
        thread::sleep(Duration::from_millis(10));
    };

    let stdout = stdout_reader
        .join()
        .map_err(|_| std::io::Error::other("读取 git 标准输出失败"))?;
    let stderr = stderr_reader
        .join()
        .map_err(|_| std::io::Error::other("读取 git 错误输出失败"))?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

pub(crate) fn is_valid_commit_hash(hash: &str) -> bool {
    (MIN_COMMIT_HASH_LEN..=MAX_COMMIT_HASH_LEN).contains(&hash.len())
        && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn allowed_path(state: &AppState, raw_path: Option<&str>) -> Result<PathBuf, OpenRepoError> {
    let requested = raw_path
        .filter(|value| !value.is_empty())
        .ok_or(OpenRepoError::MissingPath)?;
    let canonical = dunce::canonicalize(requested).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => OpenRepoError::NotFound,
        _ => OpenRepoError::Forbidden("目录无法访问"),
    })?;
    if !canonical.starts_with(&state.home) {
        return Err(OpenRepoError::Forbidden("只能访问主目录下的项目"));
    }
    if !canonical.is_dir() {
        return Err(OpenRepoError::NotFound);
    }
    Ok(canonical)
}

fn open_repo(state: &AppState, raw_path: Option<&str>) -> Result<Repo, OpenRepoError> {
    let canonical = allowed_path(state, raw_path)?;
    let output = run_git(&canonical, &["rev-parse", "--show-toplevel"])
        .map_err(|error| OpenRepoError::Internal(format!("无法执行 git：{error}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if stderr.to_ascii_lowercase().contains("not a git repository") {
            return Err(OpenRepoError::NotRepository);
        }
        return Err(OpenRepoError::Git(if stderr.is_empty() {
            format!("git rev-parse 退出状态 {}", output.status)
        } else {
            stderr
        }));
    }
    let root_text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let root = dunce::canonicalize(root_text)
        .map_err(|error| OpenRepoError::Internal(format!("无法解析仓库根目录：{error}")))?;
    if !root.starts_with(&state.home) {
        return Err(OpenRepoError::Forbidden("仓库根目录不在允许范围内"));
    }
    let head = run_git(&root, &["rev-parse", "--verify", "HEAD"])
        .map_err(|error| OpenRepoError::Internal(format!("无法检查 HEAD：{error}")))?;
    let head_hash = if head.status.success() {
        let value = String::from_utf8_lossy(&head.stdout).trim().to_string();
        (!value.is_empty()).then_some(value)
    } else {
        None
    };
    let has_head = head_hash.is_some();
    Ok(Repo {
        root,
        has_head,
        head_hash,
    })
}

/// 将客户端给出的仓库相对路径转换为 Git 使用的 `/` 分隔路径及本机文件系统路径。
///
/// Git 的 revision 语法（例如 `HEAD:src/main.rs`）始终使用 `/`；Windows 的原生路径解析
/// 会把 `/` 和 `\` 都识别为分隔符，但序列化回字符串时却变成 `\`，不能直接传给 Git 或前端。
fn normalize_repo_path(raw: &str) -> Result<(String, PathBuf), Response> {
    if raw.is_empty() || raw.len() > 4096 || raw.contains('\0') {
        return Err(api_error(StatusCode::BAD_REQUEST, "文件路径无效"));
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "文件路径必须是仓库相对路径",
        ));
    }
    let mut normalized = PathBuf::new();
    let mut git_parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => {
                let text = part
                    .to_str()
                    .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "文件路径必须是 UTF-8"))?;
                normalized.push(part);
                git_parts.push(text.to_string());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(api_error(StatusCode::BAD_REQUEST, "文件路径越界"));
            }
        }
    }
    if git_parts.is_empty() {
        return Err(api_error(StatusCode::BAD_REQUEST, "文件路径无效"));
    }
    if git_parts
        .first()
        .is_some_and(|part| is_git_metadata_component(part))
    {
        return Err(api_error(StatusCode::FORBIDDEN, "不允许访问 .git 内部文件"));
    }
    Ok((git_parts.join("/"), normalized))
}

fn is_git_metadata_component(component: &str) -> bool {
    #[cfg(windows)]
    {
        component.eq_ignore_ascii_case(".git")
    }
    #[cfg(not(windows))]
    {
        component == ".git"
    }
}

/// 将客户端给出的仓库相对路径规范化为绝对路径，并拒绝绝对路径、`..` 和符号链接逃逸。
fn resolve_file(repo: &Repo, raw: &str) -> Result<(String, PathBuf), Response> {
    let (relative, normalized) = normalize_repo_path(raw)?;

    let absolute = repo.root.join(&normalized);
    // 逐个检查已有路径段：工作区中指向仓库外的符号链接不能作为比较来源读取。
    let mut cursor = repo.root.clone();
    for part in normalized.components() {
        cursor.push(part);
        match std::fs::symlink_metadata(&cursor) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(api_error(
                    StatusCode::FORBIDDEN,
                    "不支持通过符号链接读取仓库外文件",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(_) => return Err(api_error(StatusCode::BAD_REQUEST, "无法读取文件路径")),
        }
    }
    let parent_ok = match absolute.parent() {
        Some(parent) if parent.exists() => dunce::canonicalize(parent)
            .map(|canonical| canonical.starts_with(&repo.root))
            .unwrap_or(false),
        Some(_) => true,
        None => false,
    };
    if !parent_ok {
        return Err(api_error(StatusCode::FORBIDDEN, "文件路径越界"));
    }
    Ok((relative, absolute))
}

fn read_worktree_file(absolute: &Path) -> Result<Vec<u8>, Response> {
    let metadata = std::fs::symlink_metadata(absolute).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            api_error(StatusCode::NOT_FOUND, "文件已在工作区中被删除或移动")
        } else {
            api_error(StatusCode::BAD_REQUEST, "无法读取工作区文件")
        }
    })?;
    if metadata.file_type().is_symlink() {
        return Err(api_error(StatusCode::FORBIDDEN, "不支持读取符号链接内容"));
    }
    if metadata.is_dir() {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "目标是目录，无法作为文本比较",
        ));
    }
    if metadata.len() > MAX_SIDE_BYTES {
        return Err(api_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "文件超过 512 KiB，无法在浏览器中比较",
        ));
    }
    std::fs::read(absolute).map_err(|_| api_error(StatusCode::BAD_REQUEST, "无法读取工作区文件"))
}

/// 读取某个版本中的文件内容；文件在该版本中不存在时返回 `None`。
fn read_git_object(repo: &Repo, spec: &str) -> Result<Option<Vec<u8>>, Response> {
    let output = run_git(&repo.root, &["cat-file", "blob", spec])
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "无法执行 git cat-file"))?;
    if !output.status.success() {
        return Ok(None);
    }
    if output.stdout.len() as u64 > MAX_SIDE_BYTES {
        return Err(api_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "文件超过 512 KiB，无法在浏览器中比较",
        ));
    }
    Ok(Some(output.stdout))
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(BINARY_PROBE_BYTES).any(|byte| *byte == 0)
}

fn decode_text(bytes: &[u8]) -> Option<String> {
    if is_binary(bytes) {
        return None;
    }
    String::from_utf8(bytes.to_vec()).ok()
}

fn human_label(status: &str) -> &'static str {
    match status {
        "untracked" => "未跟踪",
        "added" => "新增",
        "deleted" => "删除",
        "renamed" => "重命名",
        "conflicted" => "冲突",
        _ => "修改",
    }
}

/// 把 porcelain v2 的 XY 两位字母归并为界面使用的状态。
fn status_label(old_status: char, new_status: char) -> &'static str {
    match (old_status, new_status) {
        ('?', '?') => "untracked",
        ('U', _) | (_, 'U') => "conflicted",
        ('A', _) | (_, 'A') => "added",
        ('D', _) | (_, 'D') => "deleted",
        ('R', _) | ('C', _) | (_, 'R') | (_, 'C') => "renamed",
        _ => "modified",
    }
}

fn legacy_kind(status: &str) -> &'static str {
    match status {
        "untracked" => "added",
        "added" => "added",
        "deleted" => "deleted",
        "renamed" => "renamed",
        _ => "modified",
    }
}

fn branch_name(repo: &Repo) -> Option<String> {
    let output = run_git(&repo.root, &["symbolic-ref", "--short", "-q", "HEAD"]).ok()?;
    if !output.status.success() {
        return None;
    }
    let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!name.is_empty()).then_some(name)
}

#[derive(Clone, Debug, PartialEq)]
struct RefEntry {
    full_name: String,
    name: String,
    kind: &'static str,
    current: bool,
}

/// 列出可被提交图筛选的引用。只保留能解析到提交的本地分支、远程分支和 tag，
/// 并跳过 `refs/remotes/*/HEAD` 这类 symbolic ref，避免选择器出现 `origin` 这种歧义项。
fn list_refs(root: &Path) -> Result<Vec<RefEntry>, String> {
    let output = run_git(
        root,
        &[
            "for-each-ref",
            "--format=%(refname)%1f%(refname:short)%1f%(objecttype)%1f%(symref)%1f%(HEAD)%00",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
    )
    .map_err(|error| format!("无法执行 git for-each-ref：{error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "无法读取引用列表".to_string()
        } else {
            stderr
        });
    }

    let mut refs = Vec::new();
    for record in output.stdout.split(|byte| *byte == 0) {
        let text = String::from_utf8_lossy(record);
        let text = text.trim_matches(['\n', '\r']);
        if text.is_empty() {
            continue;
        }
        let mut fields = text.split('\x1f');
        let full_name = fields.next().unwrap_or("").trim();
        let name = fields.next().unwrap_or("").trim();
        let object_type = fields.next().unwrap_or("").trim();
        let symref = fields.next().unwrap_or("").trim();
        let head = fields.next().unwrap_or("").trim();
        if full_name.is_empty() || !symref.is_empty() {
            continue;
        }
        let kind = if full_name.starts_with("refs/heads/") {
            "branch"
        } else if full_name.starts_with("refs/remotes/") {
            if full_name.ends_with("/HEAD") {
                continue;
            }
            "remote"
        } else if full_name.starts_with("refs/tags/") {
            if object_type != "commit" && object_type != "tag" {
                continue;
            }
            "tag"
        } else {
            continue;
        };
        refs.push(RefEntry {
            full_name: full_name.to_string(),
            name: name.to_string(),
            kind,
            current: head == "*",
        });
    }
    refs.sort_by(|left, right| left.full_name.cmp(&right.full_name));
    Ok(refs)
}

pub(crate) fn known_ref_names(root: &Path) -> std::collections::HashSet<String> {
    list_refs(root)
        .map(|refs| refs.into_iter().map(|item| item.full_name).collect())
        .unwrap_or_default()
}

fn refs_json(refs: &[RefEntry]) -> Value {
    let entries = |kind: &str| {
        refs.iter()
            .filter(|item| item.kind == kind)
            .map(|item| {
                json!({
                    "name": item.name,
                    "fullName": item.full_name,
                    "kind": item.kind,
                    "current": item.current,
                })
            })
            .collect::<Vec<_>>()
    };
    json!({
        "local": entries("branch"),
        "remote": entries("remote"),
        "tags": entries("tag"),
    })
}

/// 轻量 HEAD 探测：只回答“当前提交和分支有没有变化”，供前端 2 秒轮询使用。
pub async fn git_head(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<RepoQuery>,
) -> Response {
    if let Err(response) = require_auth(&headers, &state) {
        return response;
    }
    let path = match allowed_path(&state, query.path.as_deref()) {
        Ok(path) => path,
        Err(error) => return error.into_response(),
    };
    let head = run_git(&path, &["rev-parse", "--verify", "HEAD"]).ok();
    let hash = head
        .as_ref()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|value| !value.is_empty());
    let branch_output = run_git(&path, &["symbolic-ref", "--short", "-q", "HEAD"]).ok();
    let branch = branch_output
        .as_ref()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|value| !value.is_empty());
    let has_head = hash.is_some();
    let detached = has_head && branch.is_none();
    json_value(json!({
        "hash": hash,
        "branch": branch,
        "hasHead": has_head,
        "detached": detached,
    }))
}

pub async fn git_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<RepoQuery>,
) -> Response {
    if let Err(response) = require_auth(&headers, &state) {
        return response;
    }
    let repo = match open_repo(&state, query.path.as_deref()) {
        Ok(repo) => repo,
        // 只有明确的“不是 Git 仓库”才返回空状态；路径、权限和 Git 本身的问题必须让前端看到。
        Err(OpenRepoError::NotRepository) => {
            return json_value(json!({
                "root": null,
                "branch": null,
                "headHash": null,
                "hasHead": false,
                "isRepo": false,
                "refs": { "local": [], "remote": [], "tags": [] },
                "changes": [],
                "staged": [],
                "files": [],
            }));
        }
        Err(error) => return error.into_response(),
    };
    let root_text = repo.root.to_string_lossy().to_string();
    let output = match run_git(
        &repo.root,
        &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
    ) {
        Ok(output) => output,
        Err(_) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, "无法执行 git status"),
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            if stderr.is_empty() {
                "无法读取 Git 状态".to_string()
            } else {
                format!("无法读取 Git 状态：{stderr}")
            },
        );
    }

    let mut changes = Vec::new();
    let mut staged = Vec::new();
    let mut legacy = Vec::new();
    let mut records = output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty());
    while let Some(record) = records.next() {
        let text = String::from_utf8_lossy(record);
        if text.starts_with("# ") {
            continue;
        }
        if let Some(rest) = text.strip_prefix("? ") {
            // `--untracked-files=all` 列出具体文件；去掉可能的目录标记即可。
            let file = rest.trim_end_matches('/').to_string();
            changes.push(json!({
                "path": file,
                "status": "untracked",
                "label": human_label("untracked"),
                "code": "??",
                "staged": false,
                "origPath": null,
            }));
            legacy.push(json!({
                "path": file,
                "status": "added",
                "code": "??",
                "staged": false,
                "state": "untracked",
            }));
            continue;
        }
        if text.starts_with("u ") {
            // u XY sub m1 m2 m3 mW h1 h2 h3 path
            let fields: Vec<&str> = text.splitn(11, ' ').collect();
            if fields.len() < 11 {
                return api_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Git 状态记录不完整（unmerged）",
                );
            }
            let file = fields[10].to_string();
            let xy = fields[1];
            changes.push(json!({
                "path": file,
                "status": "conflicted",
                "label": human_label("conflicted"),
                "code": xy,
                "staged": false,
                "origPath": null,
            }));
            legacy.push(json!({
                "path": file,
                "status": "modified",
                "code": xy,
                "staged": false,
            }));
            continue;
        }
        let (kind, rest) = if let Some(rest) = text.strip_prefix("1 ") {
            (1, rest)
        } else if let Some(rest) = text.strip_prefix("2 ") {
            (2, rest)
        } else {
            return api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("无法识别 Git 状态记录：{text}"),
            );
        };
        let field_count = if kind == 2 { 9 } else { 8 };
        let parts: Vec<&str> = rest.splitn(field_count, ' ').collect();
        if parts.len() < field_count {
            return api_error(StatusCode::INTERNAL_SERVER_ERROR, "Git 状态记录字段不足");
        }
        let xy = parts[0];
        let mut chars = xy.chars();
        let old_status = chars.next().unwrap_or('.');
        let new_status = chars.next().unwrap_or('.');
        let file = parts[field_count - 1].to_string();
        let orig_path = if kind == 2 {
            let Some(orig) = records.next() else {
                return api_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Git 重命名记录缺少旧路径",
                );
            };
            Some(String::from_utf8_lossy(orig).to_string())
        } else {
            None
        };
        let staged_flag = old_status != '.' && old_status != '?';
        let unstaged_flag = new_status != '.' && new_status != '?';
        if staged_flag {
            let label = status_label(old_status, '.');
            staged.push(json!({
                "path": file,
                "status": label,
                "label": human_label(label),
                "code": xy,
                "staged": true,
                "origPath": orig_path,
            }));
        }
        if unstaged_flag {
            let label = status_label('.', new_status);
            changes.push(json!({
                "path": file,
                "status": label,
                "label": human_label(label),
                "code": xy,
                "staged": false,
                "origPath": orig_path,
            }));
        }
        let shown = status_label(old_status, new_status);
        legacy.push(json!({
            "path": file,
            "status": legacy_kind(shown),
            "code": xy,
            "staged": staged_flag && !unstaged_flag,
        }));
    }

    let branch = branch_name(&repo);
    let refs = list_refs(&repo.root).unwrap_or_default();
    json_value(json!({
        "root": root_text,
        "isRepo": true,
        "branch": branch,
        "headHash": repo.head_hash,
        "hasHead": repo.has_head,
        "refs": refs_json(&refs),
        "changes": changes,
        "staged": staged,
        "files": legacy,
    }))
}

/// 组合差异响应的公共部分；旧内容与新内容都为空时仍会返回，由前端显示“没有差异”。
fn diff_payload(
    old_content: Option<Vec<u8>>,
    new_content: Option<Vec<u8>>,
    mut meta: Value,
) -> Response {
    let old_binary = old_content.as_deref().is_some_and(is_binary);
    let new_binary = new_content.as_deref().is_some_and(is_binary);
    let binary = old_binary || new_binary;
    let old_size = old_content.as_ref().map(Vec::len);
    let new_size = new_content.as_ref().map(Vec::len);
    if let Some(object) = meta.as_object_mut() {
        object.insert("binary".into(), json!(binary));
        object.insert("oldSize".into(), json!(old_size));
        object.insert("newSize".into(), json!(new_size));
        if binary {
            object.insert("oldText".into(), Value::Null);
            object.insert("newText".into(), Value::Null);
        } else {
            let old_text = old_content
                .as_deref()
                .and_then(decode_text)
                .unwrap_or_default();
            let new_text = new_content
                .as_deref()
                .and_then(decode_text)
                .unwrap_or_default();
            object.insert("oldText".into(), json!(old_text));
            object.insert("newText".into(), json!(new_text));
            // 不是二进制但无法按 UTF-8 解码时，两侧文字会退化为空，标记出来让前端提示。
            let lossy = old_content
                .as_deref()
                .is_some_and(|bytes| decode_text(bytes).is_none())
                || new_content
                    .as_deref()
                    .is_some_and(|bytes| decode_text(bytes).is_none());
            object.insert("unreadableEncoding".into(), json!(lossy));
        }
    }
    json_value(meta)
}

/// 单个工作区文件的差异：
/// - `scope=unstaged`（默认）比较暂存区与工作区，适用于「更改」分组；未跟踪文件原始侧为空；
/// - `scope=staged` 比较 HEAD 与暂存区，适用于「暂存的更改」分组；
/// - `scope=worktree` 比较 HEAD 与工作区（整体未提交差异）。
///
/// 对重命名文件，旧内容按 `origPath` 从 HEAD 读取；因此支持 `oldPath` 查询参数。
pub async fn git_diff(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<DiffQuery>,
) -> Response {
    if let Err(response) = require_auth(&headers, &state) {
        return response;
    }
    let repo = match open_repo(&state, query.path.as_deref()) {
        Ok(repo) => repo,
        Err(error) => return error.into_response(),
    };
    let raw_file = match query.file.as_deref() {
        Some(value) if !value.is_empty() => value,
        _ => return api_error(StatusCode::BAD_REQUEST, "缺少文件路径"),
    };
    let (relative, absolute) = match resolve_file(&repo, raw_file) {
        Ok(value) => value,
        Err(response) => return response,
    };
    let scope = query.scope.as_deref().unwrap_or("unstaged");
    let declared_old_path = query
        .old_path
        .as_deref()
        .and_then(|value| resolve_file(&repo, value).ok())
        .map(|(path, _)| path);
    let old_path = declared_old_path.as_deref().unwrap_or(&relative);
    let old_relative = old_path.to_string();

    let old_content = match scope {
        "staged" | "worktree" => {
            if repo.has_head {
                match read_git_object(&repo, &format!("HEAD:{old_relative}")) {
                    Ok(value) => value,
                    Err(response) => return response,
                }
            } else {
                None
            }
        }
        "unstaged" => match read_git_object(&repo, &format!(":{old_relative}")) {
            Ok(value) => value,
            Err(response) => return response,
        },
        _ => return api_error(StatusCode::BAD_REQUEST, "不支持的 scope"),
    };
    let new_content = match scope {
        "staged" => match read_git_object(&repo, &format!(":{relative}")) {
            Ok(value) => value,
            Err(response) => return response,
        },
        _ => match read_worktree_file(&absolute) {
            Ok(value) => Some(value),
            Err(response) => {
                // 已删除文件属于正常 diff 状态：工作区侧为空。只有 HEAD/暂存区也没有该文件时才报错。
                if old_content.is_none() {
                    return response;
                }
                None
            }
        },
    };

    let meta = json!({
        "path": relative,
        "oldPath": old_relative,
        "scope": scope,
        "oldLabel": match scope {
            "staged" => "HEAD",
            "unstaged" => "暂存区",
            _ => "HEAD",
        },
        "newLabel": match scope {
            "staged" => "暂存区",
            _ => "工作区",
        },
        "oldMissing": old_content.is_none(),
        "newMissing": new_content.is_none(),
        "error": null,
    });
    diff_payload(old_content, new_content, meta)
}

pub async fn git_commit_file(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<DiffQuery>,
) -> Response {
    if let Err(response) = require_auth(&headers, &state) {
        return response;
    }
    let repo = match open_repo(&state, query.path.as_deref()) {
        Ok(repo) => repo,
        Err(error) => return error.into_response(),
    };
    let raw_file = match query.file.as_deref() {
        Some(value) if !value.is_empty() => value,
        _ => return api_error(StatusCode::BAD_REQUEST, "缺少文件路径"),
    };
    let (relative, _absolute) = match resolve_file(&repo, raw_file) {
        Ok(value) => value,
        Err(response) => return response,
    };
    let hash = match query.hash.as_deref() {
        Some(value) => value,
        None => return api_error(StatusCode::BAD_REQUEST, "缺少提交哈希"),
    };
    if !is_valid_commit_hash(hash) {
        return api_error(StatusCode::BAD_REQUEST, "提交哈希无效");
    }
    let meta = match run_git(&repo.root, &["show", "-s", "--format=%H%x1f%P", hash]) {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).to_string()
        }
        Ok(_) => return api_error(StatusCode::NOT_FOUND, "提交不存在"),
        Err(_) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, "无法读取提交信息"),
    };
    let mut fields = meta.split('\x1f');
    let full_hash = fields.next().unwrap_or("").trim().to_string();
    let parent = fields
        .next()
        .unwrap_or("")
        .split_whitespace()
        .next()
        .map(str::to_string);

    // 提交中的文件名以提交里的名字为准；对于重命名，旧内容在父提交中的 `oldPath` 里。
    let old_relative = query
        .old_path
        .as_deref()
        .and_then(|value| resolve_file(&repo, value).ok())
        .map(|(path, _)| path)
        .unwrap_or_else(|| relative.clone());
    let old_content = match &parent {
        Some(parent_hash) => {
            match read_git_object(&repo, &format!("{parent_hash}:{old_relative}")) {
                Ok(value) => value,
                Err(response) => return response,
            }
        }
        None => None,
    };
    let new_content = match read_git_object(&repo, &format!("{full_hash}:{relative}")) {
        Ok(value) => value,
        Err(response) => return response,
    };
    if old_content.is_none() && new_content.is_none() {
        return api_error(StatusCode::NOT_FOUND, "该提交中未找到此文件");
    }

    let meta = json!({
        "path": relative,
        "oldPath": old_relative,
        "scope": "commit",
        "hash": full_hash,
        "oldLabel": match parent {
            Some(_) => "父提交",
            None => "空文件（根提交）",
        },
        "newLabel": "当前提交",
        "oldMissing": old_content.is_none(),
        "newMissing": new_content.is_none(),
        "error": null,
    });
    diff_payload(old_content, new_content, meta)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_repo() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "myserver-git-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["init", "-q"])
            .status()
            .unwrap();
        Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["config", "user.email", "test@example.com"])
            .status()
            .unwrap();
        Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["config", "user.name", "Test"])
            .status()
            .unwrap();
        dir
    }

    #[test]
    fn detects_binary_and_invalid_utf8() {
        assert!(is_binary(b"abc\0def"));
        assert!(!is_binary(b"plain text\n"));
        assert!(decode_text(b"plain").is_some());
        assert!(decode_text(b"\xff\xfe").is_none());
    }

    #[test]
    fn accepts_sha1_and_sha256_commit_hashes() {
        assert!(is_valid_commit_hash("abcd"));
        assert!(is_valid_commit_hash(&"a".repeat(40)));
        assert!(is_valid_commit_hash(&"b".repeat(64)));
        assert!(!is_valid_commit_hash("abc"));
        assert!(!is_valid_commit_hash(&"a".repeat(65)));
        assert!(!is_valid_commit_hash(&"g".repeat(40)));
    }

    #[test]
    fn resolves_only_paths_inside_repository() {
        let root = temp_repo();
        let repo = Repo {
            root: root.clone(),
            has_head: false,
            head_hash: None,
        };
        assert!(resolve_file(&repo, "../outside").is_err());
        assert!(resolve_file(&repo, "/etc/passwd").is_err());
        assert!(resolve_file(&repo, "a/../../b").is_err());
        assert!(resolve_file(&repo, ".git/config").is_err());
        let (relative, absolute) = resolve_file(&repo, "src/main.rs").unwrap();
        assert_eq!(relative, "src/main.rs");
        assert_eq!(absolute, root.join("src").join("main.rs"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn nested_paths_round_trip_through_git_revision_syntax() {
        let root = temp_repo();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src").join("main.rs"), b"nested\n").unwrap();
        assert!(
            run_git(&root, &["add", "--", "src/main.rs"])
                .unwrap()
                .status
                .success()
        );
        assert!(
            run_git(
                &root,
                &["-c", "commit.gpgsign=false", "commit", "-m", "nested file",]
            )
            .unwrap()
            .status
            .success()
        );
        let repo = Repo {
            root: root.clone(),
            has_head: true,
            head_hash: None,
        };
        let raw = if cfg!(windows) {
            r"src\main.rs"
        } else {
            "src/main.rs"
        };
        let (relative, absolute) = resolve_file(&repo, raw).unwrap();
        assert_eq!(relative, "src/main.rs");
        assert_eq!(absolute, root.join("src").join("main.rs"));
        let object = read_git_object(&repo, &format!("HEAD:{relative}"))
            .unwrap()
            .unwrap();
        assert_eq!(object, b"nested\n");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[test]
    fn normalizes_windows_separators_before_passing_paths_to_git() {
        let (relative, normalized) = normalize_repo_path(r"src\main.rs").unwrap();
        assert_eq!(relative, "src/main.rs");
        assert_eq!(normalized, PathBuf::from("src").join("main.rs"));
        assert!(normalize_repo_path(r".GIT\config").is_err());
        assert!(normalize_repo_path(r"C:\repo\main.rs").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escape() {
        let root = temp_repo();
        std::os::unix::fs::symlink("/etc", root.join("leak")).unwrap();
        let repo = Repo {
            root: root.clone(),
            has_head: false,
            head_hash: None,
        };
        assert!(resolve_file(&repo, "leak/passwd").is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn lists_refs_by_namespace_and_filters_symbolic_entries() {
        let root = temp_repo();
        run_git(
            &root,
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                "init",
            ],
        )
        .unwrap();
        run_git(&root, &["branch", "feature"]).unwrap();
        run_git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]).unwrap();
        run_git(
            &root,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        )
        .unwrap();
        run_git(&root, &["tag", "v1"]).unwrap();

        let refs = list_refs(&root).unwrap();
        assert!(
            refs.iter()
                .any(|item| item.kind == "branch" && item.name == "feature" && !item.current)
        );
        assert!(
            refs.iter()
                .any(|item| item.kind == "branch" && item.current)
        );
        assert!(
            refs.iter()
                .any(|item| item.kind == "remote" && item.name == "origin/main")
        );
        assert!(!refs.iter().any(|item| item.full_name.ends_with("/HEAD")));
        assert!(
            refs.iter()
                .any(|item| item.kind == "tag" && item.name == "v1")
        );

        let payload = refs_json(&refs);
        assert_eq!(payload["local"].as_array().map(Vec::len), Some(2));
        assert_eq!(payload["remote"].as_array().map(Vec::len), Some(1));
        assert_eq!(payload["tags"].as_array().map(Vec::len), Some(1));
        let _ = std::fs::remove_dir_all(root);
    }
}
