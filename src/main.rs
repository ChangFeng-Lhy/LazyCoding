mod git;
mod session;
mod ws;

use std::{io::Read, net::SocketAddr, path::PathBuf, process::Command, sync::Arc};

use anyhow::{Context, Result};
use axum::{
    Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use clap::Parser;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower_http::services::ServeDir;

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
        .route("/api/folders", get(folders))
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
struct FolderQuery {
    path: Option<PathBuf>,
}

pub(crate) fn authorized(headers: &HeaderMap, token: &str) -> bool {
    if !ws::REQUIRE_PAIRING {
        return true;
    }
    headers.get("x-pairing-code").and_then(|v| v.to_str().ok()) == Some(token)
}

async fn folders(
    State(state): State<ws::AppState>,
    headers: HeaderMap,
    Query(query): Query<FolderQuery>,
) -> Result<Json<Value>, StatusCode> {
    if !authorized(&headers, &state.token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let requested = query.path.unwrap_or_else(|| state.home.clone());
    let path = requested
        .canonicalize()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    if !path.starts_with(&state.home) || !path.is_dir() {
        return Err(StatusCode::FORBIDDEN);
    }
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(&path)
        .map_err(|_| StatusCode::FORBIDDEN)?
        .flatten()
    {
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with('.') {
                entries.push(json!({"name": name, "path": entry.path()}));
            }
        }
    }
    entries.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(Json(
        json!({"path": path, "parent": (path != state.home).then(|| path.parent()).flatten(), "entries": entries}),
    ))
}

async fn git_timeline(
    State(state): State<ws::AppState>,
    headers: HeaderMap,
    Query(query): Query<FolderQuery>,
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
    let output = Command::new("git")
        .args([
            "-C",
            path,
            "log",
            "--all",
            "--topo-order",
            "-40",
            "--date=iso-strict",
            "--pretty=format:%H%x1f%P%x1f%s%x1f%an%x1f%ae%x1f%ad%x1f%D%x1e",
        ])
        .output()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if !output.status.success() {
        return Ok(Json(json!({"commits": []})));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let commits: Vec<Value> = text
        .split('\x1e')
        .filter_map(|record| {
            let mut fields = record.trim().split('\x1f');
            let hash = fields.next()?;
            if hash.is_empty() {
                return None;
            }
            let parents: Vec<&str> = fields.next().unwrap_or("").split_whitespace().collect();
            let subject = fields.next().unwrap_or("");
            let author = fields.next().unwrap_or("");
            let email = fields.next().unwrap_or("");
            let date = fields.next().unwrap_or("");
            let decorations = fields.next().unwrap_or("");
            Some(json!({
                "hash": hash,
                "short": &hash[..hash.len().min(7)],
                "parents": parents,
                "subject": subject,
                "author": author,
                "email": email,
                "date": date,
                "refs": parse_refs(decorations),
            }))
        })
        .collect();
    Ok(Json(json!({ "commits": commits })))
}

fn parse_refs(raw: &str) -> Vec<Value> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split(", ")
        .filter_map(|item| {
            let item = item.trim();
            if item.is_empty() {
                return None;
            }
            let (kind, name) = if let Some(name) = item.strip_prefix("HEAD -> ") {
                ("head", name)
            } else if item == "HEAD" {
                ("head", "HEAD")
            } else if let Some(name) = item.strip_prefix("tag: ") {
                ("tag", name)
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

    let meta = Command::new("git")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args([
            "-C",
            path,
            "show",
            "-s",
            "--date=iso-strict",
            "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%ad%x1f%s%x1f%b",
            &hash,
        ])
        .output()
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

    // 用 `-z` 读取重命名信息，避免路径含空格或特殊字符时解析错位。
    let numstat = Command::new("git")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args([
            "-C",
            path,
            "show",
            "--format=",
            "--numstat",
            "-z",
            "-M",
            &hash,
        ])
        .output()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let name_status = Command::new("git")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args([
            "-C",
            path,
            "show",
            "--format=",
            "--name-status",
            "-z",
            "-M",
            &hash,
        ])
        .output()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut stats: Vec<(String, String, String)> = Vec::new();
    let mut stat_records = numstat
        .stdout
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty());
    while let Some(record) = stat_records.next() {
        let text = String::from_utf8_lossy(record);
        let mut parts = text.splitn(3, '\t');
        let Some(added) = parts.next() else { continue };
        let Some(deleted) = parts.next() else { continue };
        let Some(first_path) = parts.next() else { continue };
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
            stats.push((added.to_string(), deleted.to_string(), first_path.to_string()));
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
