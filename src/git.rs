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

use crate::state::AppState;

mod actions;
pub use actions::{ACTION_ROUTE, BATCH_ACTION_ROUTE, git_action, git_batch_action};

/// 单侧内容大小上限（512 KiB）：超过后不返回正文，避免把大文件整段送进浏览器。
const MAX_SIDE_BYTES: u64 = 512 * 1024;
/// 二进制探测读取的字节数。
const BINARY_PROBE_BYTES: usize = 8 * 1024;
/// 后台 Git 查询的最长等待时间，避免网络盘或异常仓库永久占住请求。
const GIT_TIMEOUT: Duration = Duration::from_secs(10);
/// Git 允许使用 4 位以上的缩写哈希；SHA-256 仓库的完整哈希长度是 64 位。
const MIN_COMMIT_HASH_LEN: usize = 4;
const MAX_COMMIT_HASH_LEN: usize = 64;

/// 聚合后的提交 diff 统计。文件数与行数必须来自同一次 `--numstat` 解析。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CommitDiffStats {
    pub files: usize,
    pub insertions: u64,
    pub deletions: u64,
    pub binary_files: usize,
}

impl CommitDiffStats {
    pub(crate) const fn empty() -> Self {
        Self {
            files: 0,
            insertions: 0,
            deletions: 0,
            binary_files: 0,
        }
    }

    pub(crate) fn add_numstat(
        &mut self,
        added: Option<u64>,
        deleted: Option<u64>,
    ) -> Result<(), String> {
        self.files += 1;
        match (added, deleted) {
            (Some(added), Some(deleted)) => {
                self.insertions = self
                    .insertions
                    .checked_add(added)
                    .ok_or_else(|| "Git 插入行数溢出".to_string())?;
                self.deletions = self
                    .deletions
                    .checked_add(deleted)
                    .ok_or_else(|| "Git 删除行数溢出".to_string())?;
            }
            _ => self.binary_files += 1,
        }
        Ok(())
    }
}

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
    GitUnavailable(String),
    Git(String),
    Internal(String),
}

#[cfg(windows)]
const GIT_UNAVAILABLE_MESSAGE: &str =
    "未找到 Git for Windows 或 MinGit，请安装 Git 并确认 git.exe 位于 PATH 中。";
#[cfg(not(windows))]
const GIT_UNAVAILABLE_MESSAGE: &str = "未找到 Git，请安装 Git 并确认 git 可执行文件位于 PATH 中。";

pub(crate) fn git_error_status(error: &std::io::Error) -> StatusCode {
    if error.kind() == std::io::ErrorKind::NotFound {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    }
}

pub(crate) fn git_error_message(error: &std::io::Error, operation: &str) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        GIT_UNAVAILABLE_MESSAGE.to_string()
    } else {
        format!("{operation}：{error}")
    }
}

pub(crate) fn git_error_response(error: std::io::Error, operation: &str) -> Response {
    api_error(
        git_error_status(&error),
        git_error_message(&error, operation),
    )
}

impl OpenRepoError {
    fn into_response(self) -> Response {
        match self {
            Self::MissingPath => api_error(StatusCode::BAD_REQUEST, "缺少仓库路径"),
            Self::NotFound => api_error(StatusCode::NOT_FOUND, "目录不存在或无法访问"),
            Self::Forbidden(message) => api_error(StatusCode::FORBIDDEN, message),
            Self::NotRepository => api_error(StatusCode::BAD_REQUEST, "该目录不是 Git 仓库"),
            Self::GitUnavailable(message) => api_error(StatusCode::SERVICE_UNAVAILABLE, message),
            Self::Git(message) => api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Git 仓库读取失败：{message}"),
            ),
            Self::Internal(message) => api_error(StatusCode::INTERNAL_SERVER_ERROR, message),
        }
    }
}

fn is_not_repository_message(stderr: &[u8]) -> bool {
    let message = String::from_utf8_lossy(stderr).to_lowercase();
    message.contains("not a git repository") || message.contains("不是 git 仓库")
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

#[cfg(test)]
mod error_tests {
    use super::*;

    #[test]
    fn recognizes_non_repository_output_in_common_locales() {
        assert!(is_not_repository_message(
            b"fatal: not a git repository (or any parent up to mount point /)"
        ));
        assert!(is_not_repository_message(
            "致命错误：不是 Git 仓库（或者直至挂载点 / 的任何父目录）".as_bytes()
        ));
        assert!(!is_not_repository_message(
            b"fatal: detected dubious ownership in repository"
        ));
    }

    #[test]
    fn missing_git_is_a_service_dependency_error() {
        let error = std::io::Error::new(std::io::ErrorKind::NotFound, "git.exe");
        assert_eq!(git_error_status(&error), StatusCode::SERVICE_UNAVAILABLE);
        assert!(git_error_message(&error, "ignored").contains("Git"));

        let response = git_error_response(error, "ignored");
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[test]
    fn repository_metadata_is_rejected_in_every_path_component() {
        for path in ["src/.git/config", "src/.git./config", "src/GIT~1/config"] {
            let error = normalize_repo_path(path).unwrap_err();
            assert_eq!(error.status(), StatusCode::FORBIDDEN, "{path}");
        }
    }
}

fn classify_git_error(error: std::io::Error) -> OpenRepoError {
    if error.kind() == std::io::ErrorKind::NotFound {
        OpenRepoError::GitUnavailable(GIT_UNAVAILABLE_MESSAGE.into())
    } else {
        OpenRepoError::Internal(format!("无法执行 git：{error}"))
    }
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
    if crate::authorized(headers, state) {
        Ok(())
    } else {
        Err(api_error(StatusCode::UNAUTHORIZED, "配对码无效"))
    }
}

fn git_program() -> std::io::Result<std::ffi::OsString> {
    crate::platform::shell::discover_system_git()
        .map(|path| path.into_os_string())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Git for Windows/MinGit was not found on PATH or in a supported installation",
            )
        })
}

pub(crate) fn run_git(root: &Path, args: &[&str]) -> std::io::Result<Output> {
    run_git_command(root, args, false, None)
}

fn run_git_command(
    root: &Path,
    args: &[&str],
    action: bool,
    input: Option<&[u8]>,
) -> std::io::Result<Output> {
    let mut command = Command::new(git_program()?);
    if action {
        // A server started from another Git worktree must still target this repository.
        for name in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_NAMESPACE",
            "GIT_LITERAL_PATHSPECS",
            "GIT_GLOB_PATHSPECS",
            "GIT_NOGLOB_PATHSPECS",
            "GIT_ICASE_PATHSPECS",
            "GIT_PREFIX",
        ] {
            command.env_remove(name);
        }
        // check-ignore accepts concrete paths and explicitly rejects literal pathspec magic.
        if args.first() != Some(&"check-ignore") {
            command.arg("--literal-pathspecs");
        }
        command.args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
        ]);
    }
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = command
        .arg("-C")
        .arg(root)
        // 后台查询不取得可选的锁（例如刷新索引），也不应等待终端输入或运行钩子/编辑器。
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", ":")
        // Git 的错误文本会随系统语言变化；固定为英文，避免把“不是仓库”误判成读取失败。
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .env("LANGUAGE", "C")
        .args(["-c", "log.showSignature=false"])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    if let Some(input) = input {
        use std::io::Write;
        let mut stdin = child.stdin.take().expect("Git stdin is piped");
        // The input is one bounded file name. A command that exits early may close stdin first.
        let _ = stdin.write_all(input);
    }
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
            #[cfg(windows)]
            let _ = crate::platform::windows::process::terminate_process_tree(child.id());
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

/// 以第一父提交为基线读取真实 Git diff 统计。
///
/// - 普通提交与合并提交：`git diff <first-parent> <commit>`；
/// - 根提交：`git diff-tree --root`，其语义等同于与空树比较；
/// - 重命名：显式传 `-M`，一条重命名记录只计一个文件；
/// - 二进制：Git 输出 `-` 行数，文件仍计数，但插入/删除按 0 聚合；
/// - 空提交/空 diff：没有 numstat 记录，结果为全 0。
#[cfg(test)]
pub(crate) fn commit_diff_stats(
    root: &Path,
    hash: &str,
    first_parent: Option<&str>,
) -> Result<CommitDiffStats, String> {
    let args: Vec<String> = if let Some(parent) = first_parent {
        vec![
            "diff".to_string(),
            "--numstat".to_string(),
            "-z".to_string(),
            "-M".to_string(),
            "--no-ext-diff".to_string(),
            parent.to_string(),
            hash.to_string(),
            "--".to_string(),
        ]
    } else {
        vec![
            "diff-tree".to_string(),
            "--root".to_string(),
            "--no-commit-id".to_string(),
            "-r".to_string(),
            "--numstat".to_string(),
            "-z".to_string(),
            "-M".to_string(),
            "--no-ext-diff".to_string(),
            hash.to_string(),
            "--".to_string(),
        ]
    };
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = run_git(root, &arg_refs).map_err(|error| format!("无法执行 git diff：{error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("git diff 退出状态 {}", output.status)
        } else {
            stderr
        });
    }
    parse_numstat_z(&output.stdout)
}

pub(crate) fn parse_numstat_count(raw: &str) -> Result<Option<u64>, String> {
    if raw == "-" {
        return Ok(None);
    }
    raw.parse::<u64>()
        .map(Some)
        .map_err(|_| format!("Git numstat 行数无效：{raw}"))
}

/// 解析 `git diff --numstat -z` 输出。
///
/// 非重命名记录是 `added\tdeleted\tpath\0`；重命名/复制记录是
/// `added\tdeleted\t\0old\0new\0`。解析时每个顶层记录只计一个文件。
#[cfg(test)]
pub(crate) fn parse_numstat_z(stdout: &[u8]) -> Result<CommitDiffStats, String> {
    let records: Vec<&[u8]> = stdout.split(|byte| *byte == 0).collect();
    let mut stats = CommitDiffStats::empty();
    let mut index = 0;
    while index < records.len() {
        let record = records[index];
        index += 1;
        if record.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(record);
        let mut fields = text.splitn(3, '\t');
        let added = fields
            .next()
            .ok_or_else(|| "Git numstat 记录缺少插入数".to_string())?;
        let deleted = fields
            .next()
            .ok_or_else(|| "Git numstat 记录缺少删除数".to_string())?;
        let path = fields
            .next()
            .ok_or_else(|| "Git numstat 记录缺少路径".to_string())?;

        if path.is_empty() {
            // 重命名/复制：随后两个 NUL 字段分别是旧路径和新路径。
            if index + 2 > records.len() {
                return Err("Git numstat 重命名记录缺少路径字段".to_string());
            }
            index += 2;
        }

        let additions = parse_numstat_count(added)?;
        let deletions = parse_numstat_count(deleted)?;
        stats.add_numstat(additions, deletions)?;
    }
    Ok(stats)
}

fn allowed_path(state: &AppState, raw_path: Option<&str>) -> Result<PathBuf, OpenRepoError> {
    let requested = raw_path
        .filter(|value| !value.is_empty())
        .ok_or(OpenRepoError::MissingPath)?;
    let canonical = dunce::canonicalize(requested).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => OpenRepoError::NotFound,
        _ => OpenRepoError::Forbidden("目录无法访问"),
    })?;
    let allowed = match state.endpoint {
        crate::state::EndpointKind::Local => state.runtime.is_local_project_path(&canonical),
        crate::state::EndpointKind::Lan | crate::state::EndpointKind::Public => {
            state.runtime.is_remote_project(&canonical)
        }
    };
    if !allowed {
        return Err(OpenRepoError::Forbidden(
            "只能访问已授权或当前打开的项目目录",
        ));
    }
    if !canonical.is_dir() {
        return Err(OpenRepoError::NotFound);
    }
    Ok(canonical)
}

fn open_repo(state: &AppState, raw_path: Option<&str>) -> Result<Repo, OpenRepoError> {
    open_repo_with(state, raw_path, run_git)
}

fn open_repo_with(
    state: &AppState,
    raw_path: Option<&str>,
    git: fn(&Path, &[&str]) -> std::io::Result<Output>,
) -> Result<Repo, OpenRepoError> {
    let canonical = allowed_path(state, raw_path)?;
    let output = git(&canonical, &["rev-parse", "--show-toplevel"]).map_err(classify_git_error)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if is_not_repository_message(&output.stderr) {
            return Err(OpenRepoError::NotRepository);
        }
        return Err(OpenRepoError::Git(if stderr.is_empty() {
            format!("git rev-parse 退出状态 {}", output.status)
        } else {
            stderr
        }));
    }
    let root_text = String::from_utf8_lossy(&output.stdout);
    let root = dunce::canonicalize(root_text.strip_suffix('\n').unwrap_or(&root_text))
        .map_err(|error| OpenRepoError::Internal(format!("无法解析仓库根目录：{error}")))?;
    let allowed_root = match state.endpoint {
        crate::state::EndpointKind::Local => state.runtime.is_local_project_path(&root),
        crate::state::EndpointKind::Lan | crate::state::EndpointKind::Public => {
            state.runtime.is_remote_project(&root)
        }
    };
    if !allowed_root {
        return Err(OpenRepoError::Forbidden("仓库根目录不在允许范围内"));
    }
    let head = git(&root, &["rev-parse", "--verify", "HEAD"])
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
    if crate::platform::windows_path::is_git_metadata_path(&normalized) {
        return Err(api_error(StatusCode::FORBIDDEN, "不允许访问 .git 内部文件"));
    }
    Ok((git_parts.join("/"), normalized))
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
            .map(|canonical| path_is_within_repo(&repo.root, &canonical))
            .unwrap_or(false),
        Some(_) => true,
        None => false,
    };
    if !parent_ok {
        return Err(api_error(StatusCode::FORBIDDEN, "文件路径越界"));
    }
    Ok((relative, absolute))
}

#[cfg(windows)]
fn path_is_within_repo(root: &Path, candidate: &Path) -> bool {
    crate::platform::windows_path::contains(root, candidate)
}

#[cfg(not(windows))]
fn path_is_within_repo(root: &Path, candidate: &Path) -> bool {
    candidate.starts_with(root)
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
        .map_err(|error| git_error_response(error, "无法执行 git cat-file"))?;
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
    let head = match run_git(&path, &["rev-parse", "--verify", "HEAD"]) {
        Ok(output) => output,
        Err(error) => return git_error_response(error, "无法读取 Git HEAD"),
    };
    let hash = head
        .status
        .success()
        .then(|| String::from_utf8_lossy(&head.stdout).trim().to_string())
        .filter(|value| !value.is_empty());
    let branch_output = match run_git(&path, &["symbolic-ref", "--short", "-q", "HEAD"]) {
        Ok(output) => output,
        Err(error) => return git_error_response(error, "无法读取 Git 分支"),
    };
    let branch = branch_output
        .status
        .success()
        .then(|| {
            String::from_utf8_lossy(&branch_output.stdout)
                .trim()
                .to_string()
        })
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
        Err(error) => return git_error_response(error, "无法执行 git status"),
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

    let records = match parse_status(&output.stdout) {
        Ok(records) => records,
        Err(error) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    let availability = actions::ActionAvailability::new(&repo, &records);
    let mut changes = Vec::new();
    let mut staged = Vec::new();
    let mut legacy = Vec::new();
    for record in &records {
        let file = String::from_utf8_lossy(record.path);
        let orig_path = record.orig_path.map(String::from_utf8_lossy);
        let (old_status, new_status) = record.xy();
        let staged_flag = record.staged();
        let unstaged_flag = record.unstaged();
        let show_row = |status, is_staged| {
            json!({
                "path": file,
                "status": status,
                "label": human_label(status),
                "code": record.code,
                "staged": is_staged,
                "origPath": orig_path,
                "actions": availability.for_row(&repo, record, is_staged),
            })
        };
        if staged_flag {
            staged.push(show_row(status_label(old_status, '.'), true));
        }
        if unstaged_flag {
            let status = if record.untracked() {
                "untracked"
            } else if record.conflicted {
                "conflicted"
            } else {
                status_label('.', new_status)
            };
            changes.push(show_row(status, false));
        }
        let mut entry = json!({
            "path": file,
            "status": legacy_kind(status_label(old_status, new_status)),
            "code": record.code,
            "staged": staged_flag && !unstaged_flag,
        });
        if record.untracked() {
            entry["status"] = json!("added");
            entry["state"] = json!("untracked");
        } else if record.conflicted {
            entry["status"] = json!("modified");
        }
        legacy.push(entry);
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

struct StatusRecord<'a> {
    path: &'a [u8],
    orig_path: Option<&'a [u8]>,
    code: &'a str,
    conflicted: bool,
    submodule: bool,
    special_mode: bool,
}

impl StatusRecord<'_> {
    fn xy(&self) -> (char, char) {
        (
            char::from(self.code.as_bytes()[0]),
            char::from(self.code.as_bytes()[1]),
        )
    }

    fn untracked(&self) -> bool {
        self.code == "??"
    }

    fn staged(&self) -> bool {
        !self.conflicted && !self.untracked() && self.xy().0 != '.'
    }

    fn unstaged(&self) -> bool {
        self.conflicted || self.untracked() || self.xy().1 != '.'
    }
}

fn parse_status(stdout: &[u8]) -> Result<Vec<StatusRecord<'_>>, &'static str> {
    let mut fields = stdout
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty());
    let mut records = Vec::new();
    while let Some(record) = fields.next() {
        const INVALID: &str = "Git 状态记录不完整";
        let mut entry = StatusRecord {
            path: &[],
            orig_path: None,
            code: "??",
            conflicted: false,
            submodule: false,
            special_mode: false,
        };
        match record {
            [b'#', b' ', ..] => continue,
            [b'?', b' ', path @ ..] => entry.path = path.strip_suffix(b"/").unwrap_or(path),
            [kind @ (b'1' | b'2' | b'u'), b' ', rest @ ..] => {
                let count = match kind {
                    b'u' => 10,
                    b'2' => 9,
                    _ => 8,
                };
                let parts: Vec<_> = rest.splitn(count, |byte| *byte == b' ').collect();
                if parts.len() != count || parts[0].len() != 2 {
                    return Err(INVALID);
                }
                entry.code = std::str::from_utf8(parts[0]).map_err(|_| INVALID)?;
                entry.path = parts[count - 1];
                entry.conflicted = *kind == b'u';
                entry.submodule = parts[1].starts_with(b"S");
                let mode_end = if entry.conflicted { 6 } else { 5 };
                entry.special_mode = parts[2..mode_end]
                    .iter()
                    .any(|mode| matches!(*mode, b"120000" | b"160000"));
                if *kind == b'2' {
                    entry.orig_path = Some(fields.next().ok_or(INVALID)?);
                }
            }
            _ => return Err(INVALID),
        }
        records.push(entry);
    }
    Ok(records)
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
        Err(error) => return git_error_response(error, "无法读取提交信息"),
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
        let dir = dunce::canonicalize(dir).unwrap();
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
        Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["config", "core.autocrlf", "false"])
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
    fn git_queries_use_stable_non_repository_diagnostics() {
        let dir = std::env::temp_dir().join(format!(
            "myserver-git-non-repo-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let output = run_git(&dir, &["rev-parse", "--show-toplevel"]).unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("not a git repository"),
            "unexpected git diagnostic: {stderr}"
        );
        assert!(is_not_repository_message(&output.stderr));

        let _ = std::fs::remove_dir_all(dir);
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

    // Windows Path components interpret backslashes and drive prefixes natively.
    #[cfg(windows)]
    #[test]
    fn normalizes_windows_separators_before_passing_paths_to_git() {
        let (relative, normalized) = normalize_repo_path(r"src\main.rs").unwrap();
        assert_eq!(relative, "src/main.rs");
        assert_eq!(normalized, PathBuf::from("src").join("main.rs"));
        assert!(normalize_repo_path(r".GIT\config").is_err());
        assert!(normalize_repo_path(r"C:\repo\main.rs").is_err());
    }

    #[test]
    fn rejects_symlink_escape() {
        let root = temp_repo();
        let outside = root.with_file_name(format!(
            "{}-outside",
            root.file_name().unwrap().to_string_lossy()
        ));
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), b"outside repository").unwrap();
        let junction = root.join("leak");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &junction).unwrap();
        #[cfg(windows)]
        {
            let status = Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(&junction)
                .arg(&outside)
                .status()
                .unwrap();
            assert!(status.success(), "could not create a directory junction");
        }
        let repo = Repo {
            root: root.clone(),
            has_head: false,
            head_hash: None,
        };
        assert!(resolve_file(&repo, "leak/secret.txt").is_err());
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(outside);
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

    fn git_ok(root: &Path, args: &[&str]) -> String {
        let output = run_git(root, args).unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn commit_ok(root: &Path, extra_args: &[&str]) {
        let mut args = vec!["-c", "commit.gpgsign=false", "commit", "-q"];
        args.extend_from_slice(extra_args);
        git_ok(root, &args);
    }

    fn parse_shortstat_oracle(text: &str) -> CommitDiffStats {
        let mut stats = CommitDiffStats {
            files: 0,
            insertions: 0,
            deletions: 0,
            binary_files: 0,
        };
        for part in text.split(',') {
            let tokens: Vec<&str> = part.split_whitespace().collect();
            let Some(value) = tokens.first().and_then(|token| token.parse::<u64>().ok()) else {
                continue;
            };
            if part.contains("file changed") || part.contains("files changed") {
                stats.files = usize::try_from(value).unwrap();
            } else if part.contains("insertion") {
                stats.insertions = value;
            } else if part.contains("deletion") {
                stats.deletions = value;
            }
        }
        stats
    }

    fn parse_plain_numstat_oracle(text: &str) -> CommitDiffStats {
        let mut stats = CommitDiffStats {
            files: 0,
            insertions: 0,
            deletions: 0,
            binary_files: 0,
        };
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let mut fields = line.splitn(3, '\t');
            let added = fields.next().unwrap_or("");
            let deleted = fields.next().unwrap_or("");
            stats.files += 1;
            match (
                parse_numstat_count(added).unwrap(),
                parse_numstat_count(deleted).unwrap(),
            ) {
                (Some(added), Some(deleted)) => {
                    stats.insertions += added;
                    stats.deletions += deleted;
                }
                _ => stats.binary_files += 1,
            }
        }
        stats
    }

    fn oracle_diff_args(hash: &str, first_parent: Option<&str>, stat_arg: &str) -> Vec<String> {
        if let Some(parent) = first_parent {
            vec![
                "diff".to_string(),
                stat_arg.to_string(),
                "-M".to_string(),
                parent.to_string(),
                hash.to_string(),
                "--".to_string(),
            ]
        } else {
            vec![
                "diff-tree".to_string(),
                "--root".to_string(),
                "--no-commit-id".to_string(),
                "-r".to_string(),
                stat_arg.to_string(),
                hash.to_string(),
                "--".to_string(),
            ]
        }
    }

    fn assert_stats_match_git_oracle(root: &Path, hash: &str, first_parent: Option<&str>) {
        let stats = commit_diff_stats(root, hash, first_parent).unwrap();

        let shortstat_args = oracle_diff_args(hash, first_parent, "--shortstat");
        let shortstat_refs: Vec<&str> = shortstat_args.iter().map(String::as_str).collect();
        let shortstat_output = run_git(root, &shortstat_refs).unwrap();
        assert!(shortstat_output.status.success());
        let shortstat_oracle =
            parse_shortstat_oracle(&String::from_utf8_lossy(&shortstat_output.stdout));
        assert_eq!(
            (stats.files, stats.insertions, stats.deletions),
            (
                shortstat_oracle.files,
                shortstat_oracle.insertions,
                shortstat_oracle.deletions,
            ),
            "shortstat oracle mismatch for {hash}"
        );

        let numstat_args = oracle_diff_args(hash, first_parent, "--numstat");
        let numstat_refs: Vec<&str> = numstat_args.iter().map(String::as_str).collect();
        let numstat_output = run_git(root, &numstat_refs).unwrap();
        assert!(numstat_output.status.success());
        let numstat_oracle =
            parse_plain_numstat_oracle(&String::from_utf8_lossy(&numstat_output.stdout));
        assert_eq!(stats, numstat_oracle, "numstat oracle mismatch for {hash}");
    }

    #[test]
    fn parses_numstat_records_for_renames_binaries_and_empty_diffs() {
        assert_eq!(
            parse_numstat_z(b"").unwrap(),
            CommitDiffStats {
                files: 0,
                insertions: 0,
                deletions: 0,
                binary_files: 0,
            }
        );
        assert_eq!(
            parse_numstat_z(b"2\t1\tplain.txt\0-\t-\tblob.bin\x000\t0\t\0old.txt\0new.txt\0")
                .unwrap(),
            CommitDiffStats {
                files: 3,
                insertions: 2,
                deletions: 1,
                binary_files: 1,
            }
        );
    }

    #[test]
    fn diff_stats_match_git_oracle_for_root_empty_rename_binary_and_merges() {
        let root = temp_repo();
        git_ok(&root, &["config", "commit.gpgsign", "false"]);

        std::fs::write(root.join("alpha.txt"), b"one\ntwo\n").unwrap();
        std::fs::write(root.join("blob.bin"), [0_u8, 1, 2, 3]).unwrap();
        std::fs::write(root.join("empty.dat"), b"").unwrap();
        git_ok(&root, &["add", "-A"]);
        commit_ok(&root, &["-m", "root"]);
        let root_hash = git_ok(&root, &["rev-parse", "HEAD"]);
        let root_stats = commit_diff_stats(&root, &root_hash, None).unwrap();
        assert_eq!(
            root_stats,
            CommitDiffStats {
                files: 3,
                insertions: 2,
                deletions: 0,
                binary_files: 1,
            }
        );
        assert_stats_match_git_oracle(&root, &root_hash, None);

        std::fs::rename(root.join("alpha.txt"), root.join("renamed.txt")).unwrap();
        git_ok(&root, &["add", "-A"]);
        commit_ok(&root, &["-m", "rename only"]);
        let rename_hash = git_ok(&root, &["rev-parse", "HEAD"]);
        let rename_parent = git_ok(&root, &["rev-parse", "HEAD^"]);
        let rename_stats = commit_diff_stats(&root, &rename_hash, Some(&rename_parent)).unwrap();
        assert_eq!(
            rename_stats,
            CommitDiffStats {
                files: 1,
                insertions: 0,
                deletions: 0,
                binary_files: 0,
            }
        );
        assert_stats_match_git_oracle(&root, &rename_hash, Some(&rename_parent));

        std::fs::rename(root.join("renamed.txt"), root.join("beta.txt")).unwrap();
        std::fs::write(root.join("beta.txt"), b"one\ntwo\nthree\n").unwrap();
        git_ok(&root, &["add", "-A"]);
        commit_ok(&root, &["-m", "rename and edit"]);
        let edited_hash = git_ok(&root, &["rev-parse", "HEAD"]);
        let edited_parent = git_ok(&root, &["rev-parse", "HEAD^"]);
        let edited_stats = commit_diff_stats(&root, &edited_hash, Some(&edited_parent)).unwrap();
        assert_eq!(edited_stats.files, 1);
        assert_eq!(edited_stats.binary_files, 0);
        assert_stats_match_git_oracle(&root, &edited_hash, Some(&edited_parent));

        std::fs::write(root.join("blob.bin"), [0_u8, 9, 8, 7, 6]).unwrap();
        git_ok(&root, &["add", "-A"]);
        commit_ok(&root, &["-m", "binary"]);
        let binary_hash = git_ok(&root, &["rev-parse", "HEAD"]);
        let binary_parent = git_ok(&root, &["rev-parse", "HEAD^"]);
        let binary_stats = commit_diff_stats(&root, &binary_hash, Some(&binary_parent)).unwrap();
        assert_eq!(
            binary_stats,
            CommitDiffStats {
                files: 1,
                insertions: 0,
                deletions: 0,
                binary_files: 1,
            }
        );
        assert_stats_match_git_oracle(&root, &binary_hash, Some(&binary_parent));

        commit_ok(&root, &["--allow-empty", "-m", "empty"]);
        let empty_hash = git_ok(&root, &["rev-parse", "HEAD"]);
        let empty_parent = git_ok(&root, &["rev-parse", "HEAD^"]);
        assert_eq!(
            commit_diff_stats(&root, &empty_hash, Some(&empty_parent)).unwrap(),
            CommitDiffStats {
                files: 0,
                insertions: 0,
                deletions: 0,
                binary_files: 0,
            }
        );
        assert_stats_match_git_oracle(&root, &empty_hash, Some(&empty_parent));

        let main_branch = git_ok(&root, &["rev-parse", "--abbrev-ref", "HEAD"]);
        git_ok(&root, &["checkout", "-q", "-b", "feature"]);
        std::fs::write(root.join("feature.txt"), b"f1\nf2\nf3\n").unwrap();
        git_ok(&root, &["add", "feature.txt"]);
        commit_ok(&root, &["-m", "feature"]);
        git_ok(&root, &["checkout", "-q", &main_branch]);
        std::fs::write(root.join("main.txt"), b"m1\nm2\n").unwrap();
        git_ok(&root, &["add", "main.txt"]);
        commit_ok(&root, &["-m", "main"]);
        let main_hash = git_ok(&root, &["rev-parse", "HEAD"]);
        git_ok(
            &root,
            &["merge", "-q", "--no-ff", "feature", "-m", "merge feature"],
        );
        let merge_hash = git_ok(&root, &["rev-parse", "HEAD"]);
        let merge_parents: Vec<String> = git_ok(&root, &["show", "-s", "--format=%P", &merge_hash])
            .split_whitespace()
            .map(str::to_string)
            .collect();
        assert_eq!(
            merge_parents.first().map(String::as_str),
            Some(main_hash.as_str())
        );
        let merge_stats = commit_diff_stats(&root, &merge_hash, Some(&main_hash)).unwrap();
        assert_eq!(
            merge_stats,
            CommitDiffStats {
                files: 1,
                insertions: 3,
                deletions: 0,
                binary_files: 0,
            }
        );
        assert_stats_match_git_oracle(&root, &merge_hash, Some(&main_hash));

        git_ok(&root, &["checkout", "-q", "-b", "empty-side"]);
        std::fs::write(root.join("side2.txt"), b"side\n").unwrap();
        git_ok(&root, &["add", "side2.txt"]);
        commit_ok(&root, &["-m", "side2"]);
        git_ok(&root, &["checkout", "-q", &main_branch]);
        std::fs::write(root.join("main2.txt"), b"main2\n").unwrap();
        git_ok(&root, &["add", "main2.txt"]);
        commit_ok(&root, &["-m", "main2"]);
        let empty_merge_parent = git_ok(&root, &["rev-parse", "HEAD"]);
        git_ok(
            &root,
            &[
                "merge",
                "-q",
                "--no-ff",
                "-s",
                "ours",
                "empty-side",
                "-m",
                "empty merge",
            ],
        );
        let empty_merge = git_ok(&root, &["rev-parse", "HEAD"]);
        assert_eq!(
            commit_diff_stats(&root, &empty_merge, Some(&empty_merge_parent)).unwrap(),
            CommitDiffStats {
                files: 0,
                insertions: 0,
                deletions: 0,
                binary_files: 0,
            }
        );
        assert_stats_match_git_oracle(&root, &empty_merge, Some(&empty_merge_parent));

        let _ = std::fs::remove_dir_all(root);
    }
}
