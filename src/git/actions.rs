use std::{
    collections::BTreeSet,
    fs::{self, Metadata, OpenOptions},
    io::{self, Write},
    sync::Mutex,
};

use axum::extract::rejection::{JsonRejection, QueryRejection};

use super::*;

pub const ACTION_ROUTE: &str = "/api/git/action";
pub const BATCH_ACTION_ROUTE: &str = "/api/git/actions";

// Serialize status checks and mutations from this server. Git still owns the index lock.
static ACTION_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Action {
    Discard,
    Stage,
    Ignore,
    Unstage,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionRequest {
    action: Action,
    file: String,
    code: String,
    orig_path: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchActionRequest {
    action: Action,
    files: Vec<BatchActionFile>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct BatchActionFile {
    file: String,
    code: String,
    orig_path: Option<String>,
}

pub async fn git_action(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<RepoQuery>, QueryRejection>,
    body: Result<Json<ActionRequest>, JsonRejection>,
) -> Response {
    if let Err(response) = require_auth(&headers, &state) {
        return response;
    }
    let Ok(Query(query)) = query else {
        return api_error(StatusCode::BAD_REQUEST, "仓库路径参数无效");
    };
    let body = match body {
        Ok(Json(body)) => body,
        Err(error) => return api_error(error.status(), "Git 文件操作参数无效"),
    };

    tokio::task::spawn_blocking(move || {
        let _lock = ACTION_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let result = open_repo_with(&state, query.path.as_deref(), action_git)
            .map_err(OpenRepoError::into_response)
            .and_then(|repo| {
                validate_git_dir(&repo)?;
                apply_action(&repo, &body)
            });
        match result {
            Ok(()) => json_value(json!({ "ok": true })),
            Err(response) => response,
        }
    })
    .await
    .unwrap_or_else(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "Git 文件操作未完成"))
}

pub async fn git_batch_action(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<RepoQuery>, QueryRejection>,
    body: Result<Json<BatchActionRequest>, JsonRejection>,
) -> Response {
    if let Err(response) = require_auth(&headers, &state) {
        return response;
    }
    let Ok(Query(query)) = query else {
        return api_error(StatusCode::BAD_REQUEST, "仓库路径参数无效");
    };
    let body = match body {
        Ok(Json(body)) => body,
        Err(error) => return api_error(error.status(), "Git 批量操作参数无效"),
    };

    tokio::task::spawn_blocking(move || {
        let _lock = ACTION_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let result = open_repo_with(&state, query.path.as_deref(), action_git)
            .map_err(OpenRepoError::into_response)
            .and_then(|repo| {
                validate_git_dir(&repo)?;
                apply_batch_action(&repo, &body)
            });
        match result {
            Ok(applied) => json_value(json!({ "ok": true, "applied": applied })),
            Err(response) => response,
        }
    })
    .await
    .unwrap_or_else(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "Git 批量操作未完成"))
}

fn action_git(root: &Path, args: &[&str]) -> io::Result<Output> {
    run_git_command(root, args, true, None)
}

fn git_output(repo: &Repo, args: &[&str]) -> Result<Vec<u8>, Response> {
    let output = action_git(&repo.root, args)
        .map_err(|error| git_error_response(error, "无法执行 Git 文件操作"))?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        return Err(api_error(
            StatusCode::CONFLICT,
            format!("Git 文件操作失败：{}", reason.trim()),
        ));
    }
    Ok(output.stdout)
}

fn validate_git_dir(repo: &Repo) -> Result<(), Response> {
    let marker = repo.root.join(".git");
    let forbidden = || api_error(StatusCode::FORBIDDEN, "Git 元数据位置不安全");
    if crate::platform::windows_path::is_git_metadata_path(&repo.root) {
        return Err(forbidden());
    }
    let marker_type = fs::symlink_metadata(&marker).map_err(|_| forbidden())?;
    if is_link(&marker_type) {
        return Err(forbidden());
    }

    let output = git_output(repo, &["rev-parse", "--absolute-git-dir"])?;
    let text = std::str::from_utf8(&output).map_err(|_| forbidden())?;
    let git_dir =
        dunce::canonicalize(text.strip_suffix('\n').unwrap_or(text)).map_err(|_| forbidden())?;
    if marker_type.is_dir() {
        if git_dir != dunce::canonicalize(&marker).map_err(|_| forbidden())?
            || fs::symlink_metadata(git_dir.join("commondir")).is_ok()
        {
            return Err(forbidden());
        }
    } else if marker_type.is_file() {
        // A linked worktree has a private index and a reciprocal pointer to this .git file.
        let backlink = fs::read_to_string(git_dir.join("gitdir")).map_err(|_| forbidden())?;
        let backlink = git_dir.join(backlink.trim_end_matches(['\r', '\n']));
        if !git_dir
            .parent()
            .is_some_and(|parent| parent.ends_with("worktrees"))
            || dunce::canonicalize(backlink).ok().as_ref() != Some(&marker)
        {
            return Err(forbidden());
        }
    } else {
        return Err(forbidden());
    }

    match fs::symlink_metadata(git_dir.join("index")) {
        Ok(metadata) if is_link(&metadata) || !metadata.is_file() => Err(forbidden()),
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(forbidden()),
        _ => Ok(()),
    }
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn action_path(repo: &Repo, raw: &str) -> Result<PathBuf, Response> {
    let (relative, path) = normalize_repo_path(raw)?;
    if relative != raw
        || cfg!(windows)
            && raw
                .split('/')
                .any(|part| part.contains(':') || part.ends_with([' ', '.']))
    {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "文件路径必须使用 Git 仓库相对路径",
        ));
    }

    let mut cursor = repo.root.clone();
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        cursor.push(part);
        let metadata = match fs::symlink_metadata(&cursor) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(_) => return Err(api_error(StatusCode::CONFLICT, "无法检查工作区文件路径")),
        };
        if is_link(&metadata) {
            return Err(api_error(
                StatusCode::FORBIDDEN,
                "不支持对符号链接执行 Git 文件操作",
            ));
        }
        if parts.peek().is_some() {
            if !metadata.is_dir() || fs::symlink_metadata(cursor.join(".git")).is_ok() {
                return Err(api_error(
                    StatusCode::CONFLICT,
                    "文件路径经过非目录或嵌套 Git 仓库",
                ));
            }
        } else if !metadata.is_file() {
            return Err(api_error(
                StatusCode::CONFLICT,
                "Git 文件操作只支持普通文件",
            ));
        }
    }
    Ok(repo.root.join(path))
}

pub(super) struct ActionAvailability<'a> {
    index_paths: BTreeSet<&'a [u8]>,
    tracked_paths: BTreeSet<&'a [u8]>,
    ignore_file_available: bool,
}

impl<'a> ActionAvailability<'a> {
    pub(super) fn new(repo: &Repo, records: &[StatusRecord<'a>]) -> Self {
        let tracked = records.iter().filter(|record| !record.untracked());
        Self {
            index_paths: tracked
                .clone()
                .filter(|record| record.conflicted || record.xy().0 != 'D')
                .map(|record| record.path)
                .collect(),
            tracked_paths: tracked
                .flat_map(|record| std::iter::once(record.path).chain(record.orig_path))
                .collect(),
            ignore_file_available: action_path(repo, ".gitignore").is_ok()
                && !records
                    .iter()
                    .any(|record| record.path == b".gitignore" && record.conflicted),
        }
    }

    pub(super) fn for_row(
        &self,
        repo: &Repo,
        record: &StatusRecord<'_>,
        staged: bool,
    ) -> Vec<Action> {
        let Ok(path) = std::str::from_utf8(record.path) else {
            return vec![];
        };
        if record.submodule || record.special_mode || action_path(repo, path).is_err() {
            return vec![];
        }
        let (index, worktree) = record.xy();
        if staged {
            if index == 'R'
                && !record
                    .orig_path
                    .and_then(|old| std::str::from_utf8(old).ok())
                    .is_some_and(|old| action_path(repo, old).is_ok())
            {
                return vec![];
            }
            return vec![Action::Unstage];
        }
        if record.conflicted || matches!(worktree, 'R' | 'C' | 'A') {
            return vec![Action::Stage];
        }
        if !record.untracked() {
            return vec![Action::Discard, Action::Stage];
        }
        let mut actions = vec![Action::Discard];
        let prefix = format!("{path}/");
        let replaces_index_paths = self
            .index_paths
            .range(prefix.as_bytes()..)
            .next()
            .is_some_and(|next| next.starts_with(prefix.as_bytes()));
        if !replaces_index_paths {
            actions.push(Action::Stage);
        }
        if !replaces_index_paths
            && self.ignore_file_available
            && !self.tracked_paths.contains(path.as_bytes())
            && ignore_pattern(path).is_some()
        {
            actions.push(Action::Ignore);
        }
        actions
    }
}

struct PreparedAction {
    action: Action,
    file: String,
    path: PathBuf,
    paths: Vec<String>,
    untracked: bool,
}

fn prepare_batch_action<'a>(
    repo: &Repo,
    records: &[StatusRecord<'a>],
    availability: &ActionAvailability<'a>,
    request: &ActionRequest,
) -> Result<PreparedAction, Response> {
    let path = action_path(repo, &request.file)?;
    if let Some(old) = &request.orig_path {
        normalize_repo_path(old)?;
    }

    let staged = request.action == Action::Unstage;
    let record = records
        .iter()
        .find(|record| {
            record.path == request.file.as_bytes()
                && record.code == request.code
                && record.orig_path == request.orig_path.as_deref().map(str::as_bytes)
                && if staged {
                    record.staged()
                } else {
                    record.unstaged()
                }
        })
        .ok_or_else(|| {
            api_error(
                StatusCode::CONFLICT,
                format!("“{}”的 Git 状态已变化，请刷新后重试", request.file),
            )
        })?;

    if !availability
        .for_row(repo, record, staged)
        .contains(&request.action)
    {
        return Err(api_error(
            StatusCode::CONFLICT,
            format!("“{}”当前不支持该 Git 操作", request.file),
        ));
    }

    let mut paths = vec![request.file.clone()];
    if staged && record.xy().0 == 'R' {
        paths.extend(request.orig_path.clone());
    }
    let untracked = record.untracked();
    if !(request.action == Action::Discard && untracked) {
        let path_refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        check_index_paths(repo, &path_refs, false)?;
        if staged && let Some(head) = &repo.head_hash {
            check_head_paths(repo, &path_refs, head)?;
        }
    }
    if staged && repo.head_hash.is_none() {
        let branch = git_output(repo, &["symbolic-ref", "--quiet", "HEAD"])?;
        if !branch.starts_with(b"refs/heads/") {
            return Err(api_error(StatusCode::CONFLICT, "无法确认当前分支尚无提交"));
        }
    }

    Ok(PreparedAction {
        action: request.action,
        file: request.file.clone(),
        path,
        paths,
        untracked,
    })
}

fn execute_prepared_action(repo: &Repo, prepared: &PreparedAction) -> Result<(), Response> {
    if prepared.action == Action::Discard && prepared.untracked {
        fs::remove_file(&prepared.path).map_err(|error| file_error("无法删除未跟踪文件", error))?;
        return Ok(());
    }

    let paths: Vec<&str> = prepared.paths.iter().map(String::as_str).collect();
    match prepared.action {
        Action::Discard => {
            git_output(repo, &["restore", "--worktree", "--", &prepared.file])?;
        }
        Action::Stage => {
            git_output(repo, &["add", "-A", "--", &prepared.file])?;
        }
        Action::Unstage => {
            if let Some(head) = &repo.head_hash {
                let source = format!("--source={head}");
                let mut args = vec!["restore", "--staged", &source, "--"];
                args.extend(paths);
                git_output(repo, &args)?;
            } else {
                let mut args = vec!["update-index", "--force-remove", "--"];
                args.extend(paths);
                git_output(repo, &args)?;
            }
        }
        Action::Ignore => unreachable!("batch actions reject ignore"),
    }
    Ok(())
}

fn batch_execution_error(status: StatusCode, applied: usize, failed_path: &str) -> Response {
    let message = match status {
        StatusCode::CONFLICT => "Git 状态在批量操作过程中发生变化",
        StatusCode::FORBIDDEN => "批量操作的路径不再允许访问",
        StatusCode::SERVICE_UNAVAILABLE => "Git 在批量操作过程中不可用",
        _ => "Git 无法完成该文件操作",
    };
    let mut response = (
        status,
        Json(json!({
            "error": message,
            "applied": applied,
            "failedPath": failed_path,
        })),
    )
        .into_response();
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

fn apply_batch_action(repo: &Repo, request: &BatchActionRequest) -> Result<usize, Response> {
    if request.action == Action::Ignore {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "批量操作不支持加入 ignore",
        ));
    }
    if request.files.is_empty() {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "没有可执行的 Git 文件操作",
        ));
    }
    let mut seen = BTreeSet::new();
    if request
        .files
        .iter()
        .any(|file| !seen.insert(file.file.as_str()))
    {
        return Err(api_error(StatusCode::BAD_REQUEST, "批量操作包含重复文件"));
    }

    let output = git_output(
        repo,
        &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
    )?;
    let records = parse_status(&output)
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error))?;
    let availability = ActionAvailability::new(repo, &records);
    let mut prepared = Vec::with_capacity(request.files.len());
    for file in &request.files {
        let action_request = ActionRequest {
            action: request.action,
            file: file.file.clone(),
            code: file.code.clone(),
            orig_path: file.orig_path.clone(),
        };
        prepared.push(prepare_batch_action(
            repo,
            &records,
            &availability,
            &action_request,
        )?);
    }

    for (index, action) in prepared.iter().enumerate() {
        if let Err(response) = execute_prepared_action(repo, action) {
            return Err(batch_execution_error(
                response.status(),
                index,
                &action.file,
            ));
        }
    }
    Ok(prepared.len())
}

fn apply_action(repo: &Repo, request: &ActionRequest) -> Result<(), Response> {
    let path = action_path(repo, &request.file)?;
    if let Some(old) = &request.orig_path {
        normalize_repo_path(old)?;
    }

    let output = git_output(
        repo,
        &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
    )?;
    let records = parse_status(&output)
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error))?;
    let staged = request.action == Action::Unstage;
    let record = records.iter().find(|record| {
        record.path == request.file.as_bytes()
            && record.code == request.code
            && record.orig_path == request.orig_path.as_deref().map(str::as_bytes)
            && if staged {
                record.staged()
            } else {
                record.unstaged()
            }
    });
    let availability = ActionAvailability::new(repo, &records);
    // An exact ignore rule can hide the row after the first successful request.
    if request.action == Action::Ignore && request.code == "??" && request.orig_path.is_none() {
        if record.is_some_and(|record| {
            availability
                .for_row(repo, record, false)
                .contains(&Action::Ignore)
        }) {
            check_index_paths(repo, &[&request.file], true)?;
            return write_ignore(repo, &request.file);
        }
        if record.is_none() && path.is_file() {
            check_index_paths(repo, &[&request.file], true)?;
            if ignore_pattern(&request.file).is_some_and(|pattern| {
                read_ignore(repo).is_ok_and(|existing| contains_pattern(&existing, &pattern))
            }) {
                return Ok(());
            }
        }
    }

    let record = record
        .ok_or_else(|| api_error(StatusCode::CONFLICT, "文件的 Git 状态已变化，请刷新后重试"))?;
    if !availability
        .for_row(repo, record, staged)
        .contains(&request.action)
    {
        return Err(api_error(
            StatusCode::CONFLICT,
            "此文件当前不支持该 Git 操作",
        ));
    }

    let mut paths = vec![request.file.as_str()];
    if staged && record.xy().0 == 'R' {
        // Use the old path verified against the current status, never a client-selected second path.
        paths.extend(request.orig_path.as_deref());
    }
    if request.action == Action::Discard && record.untracked() {
        fs::remove_file(path).map_err(|error| file_error("无法删除未跟踪文件", error))?;
        return Ok(());
    }

    check_index_paths(repo, &paths, false)?;
    match request.action {
        Action::Discard => {
            git_output(repo, &["restore", "--worktree", "--", &request.file])?;
        }
        Action::Stage => {
            git_output(repo, &["add", "-A", "--", &request.file])?;
        }
        Action::Unstage => {
            if let Some(head) = &repo.head_hash {
                check_head_paths(repo, &paths, head)?;
                let source = format!("--source={head}");
                let mut args = vec!["restore", "--staged", &source, "--"];
                args.extend(paths);
                git_output(repo, &args)?;
            } else {
                let branch = git_output(repo, &["symbolic-ref", "--quiet", "HEAD"])?;
                if !branch.starts_with(b"refs/heads/") {
                    return Err(api_error(StatusCode::CONFLICT, "无法确认当前分支尚无提交"));
                }
                let mut args = vec!["update-index", "--force-remove", "--"];
                args.extend(paths);
                git_output(repo, &args)?;
            }
        }
        Action::Ignore => unreachable!("handled before index actions"),
    }
    Ok(())
}

// A literal pathspec can still match a directory prefix, so reject file/directory
// replacements where Git would otherwise remove or stage other index entries.
fn check_index_paths(repo: &Repo, paths: &[&str], require_untracked: bool) -> Result<(), Response> {
    for path in paths {
        let mut args = vec!["ls-files", "--stage", "-z", "--", path];
        args.extend(ancestors(path));
        let output = git_output(repo, &args)?;
        check_entries(&output, path, require_untracked)?;
        if require_untracked && let Some(head) = &repo.head_hash {
            let output = git_output(repo, &["ls-tree", "-r", "-z", head, "--", path])?;
            check_entries(&output, path, true)?;
        }
    }
    Ok(())
}

fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/')
        .map(move |(index, _)| &path[..index])
}

fn check_head_paths(repo: &Repo, paths: &[&str], head: &str) -> Result<(), Response> {
    for path in paths {
        let mut args = vec!["ls-tree", "-r", "-z", head, "--", path];
        args.extend(ancestors(path));
        check_entries(&git_output(repo, &args)?, path, false)?;
    }
    Ok(())
}

fn check_entries(output: &[u8], path: &str, require_untracked: bool) -> Result<(), Response> {
    let target = path.as_bytes();
    for record in output
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
            return Err(api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "无法解析 Git 文件记录",
            ));
        };
        let name = &record[tab + 1..];
        let prefixed_by = |candidate: &[u8], base: &[u8]| {
            candidate
                .strip_prefix(base)
                .is_some_and(|rest| rest.starts_with(b"/"))
        };
        if prefixed_by(name, target) || prefixed_by(target, name) {
            return Err(api_error(
                StatusCode::CONFLICT,
                "文件与目录替换涉及其他 Git 路径",
            ));
        }
        if name == target && (record.starts_with(b"120000 ") || record.starts_with(b"160000 ")) {
            return Err(api_error(
                StatusCode::FORBIDDEN,
                "不支持对符号链接或子模块执行此操作",
            ));
        }
        if name == target && require_untracked {
            return Err(api_error(
                StatusCode::CONFLICT,
                "只有未跟踪文件可以加入 ignore",
            ));
        }
    }
    Ok(())
}

fn ignore_pattern(path: &str) -> Option<String> {
    if path.eq_ignore_ascii_case(".gitignore") || path.contains(['\r', '\n']) {
        return None;
    }
    let mut pattern = String::from("/");
    for character in path.chars() {
        if matches!(character, '\\' | '*' | '?' | '[' | ']' | ' ' | '#' | '!') {
            pattern.push('\\');
        }
        pattern.push(character);
    }
    Some(pattern)
}

fn file_error(operation: &str, error: io::Error) -> Response {
    api_error(StatusCode::CONFLICT, format!("{operation}：{error}"))
}

fn read_ignore(repo: &Repo) -> Result<Vec<u8>, Response> {
    let path = action_path(repo, ".gitignore")?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(file_error("无法读取 .gitignore", error)),
    };
    let metadata = file
        .metadata()
        .map_err(|error| file_error("无法检查 .gitignore", error))?;
    if !metadata.is_file() || is_link(&metadata) {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            ".gitignore 必须是普通文件",
        ));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|error| file_error("无法读取 .gitignore", error))?;
    Ok(bytes)
}

fn contains_pattern(bytes: &[u8], pattern: &str) -> bool {
    bytes
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(bytes)
        .split(|byte| *byte == b'\n')
        .any(|line| line.strip_suffix(b"\r").unwrap_or(line) == pattern.as_bytes())
}

fn write_ignore(repo: &Repo, path: &str) -> Result<(), Response> {
    let pattern = ignore_pattern(path)
        .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "此文件路径无法写入 .gitignore"))?;
    let destination = action_path(repo, ".gitignore")?;
    let mut bytes = read_ignore(repo)?;
    // A negation in a deeper .gitignore takes precedence over any root rule.
    let input = format!("./{path}\0");
    let check = run_git_command(
        &repo.root,
        &["check-ignore", "--no-index", "-v", "-z", "--stdin"],
        true,
        Some(input.as_bytes()),
    )
    .map_err(|error| git_error_response(error, "无法检查 Git ignore 规则"))?;
    if !matches!(check.status.code(), Some(0 | 1)) {
        return Err(api_error(StatusCode::CONFLICT, "无法检查 Git ignore 规则"));
    }
    let mut fields = check.stdout.split(|byte| *byte == 0);
    let source = fields.next().unwrap_or_default();
    if ancestors(path).any(|parent| source.strip_suffix(b"/.gitignore") == Some(parent.as_bytes()))
        && fields.nth(1).is_some_and(|rule| rule.starts_with(b"!"))
    {
        return Err(api_error(
            StatusCode::CONFLICT,
            "子目录 .gitignore 的反向规则优先于仓库根规则",
        ));
    }
    let newline: &[u8] = if bytes.windows(2).any(|pair| pair == b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    };
    if !bytes.is_empty() && !bytes.ends_with(b"\n") && bytes != b"\xef\xbb\xbf" {
        bytes.extend_from_slice(newline);
    }
    bytes.extend_from_slice(pattern.as_bytes());
    bytes.extend_from_slice(newline);

    // Replace the file atomically. Even a hard link to another file is never edited in place.
    let lock = repo.root.join(".gitignore.lock");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock)
        .map_err(|error| file_error("无法创建 .gitignore 锁文件", error))?;
    let result = (|| {
        if let Ok(metadata) = fs::symlink_metadata(&destination) {
            if is_link(&metadata) || !metadata.is_file() {
                return Err(io::Error::other(".gitignore 必须是普通文件"));
            }
            file.set_permissions(metadata.permissions())?;
        }
        file.write_all(&bytes)?;
        drop(file);
        fs::rename(&lock, &destination)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&lock);
    }
    result.map_err(|error| file_error("无法更新 .gitignore", error))
}

#[cfg(test)]
mod tests;
