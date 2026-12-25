use std::{net::IpAddr, path::PathBuf, sync::Arc, time::Duration};

use axum::{
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode, header::ORIGIN},
    response::{IntoResponse, Response},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{sync::broadcast, time::timeout};

use crate::session::{HistoryChunk, SessionEvent, SessionManager};

const AUTH_TIMEOUT: Duration = Duration::from_secs(10);

pub const REQUIRE_PAIRING: bool = false;

#[derive(Clone)]
pub struct AppState {
    pub token: Arc<str>,
    pub sessions: Arc<SessionManager>,
    pub home: PathBuf,
}

pub async fn websocket_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if let Some(origin) = headers.get(ORIGIN) {
        let allowed = origin.to_str().map(is_allowed_origin).unwrap_or(false);
        if !allowed {
            return StatusCode::FORBIDDEN.into_response();
        }
    }

    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn handle_socket(socket: WebSocket, state: AppState) {
    let (mut sender, mut receiver) = socket.split();

    let auth_message = timeout(AUTH_TIMEOUT, receiver.next()).await;
    let Some(Ok(Message::Text(text))) = auth_message.ok().flatten() else {
        let _ = close_with(&mut sender, json!({ "type": "auth_failed" })).await;
        return;
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        let _ = close_with(&mut sender, json!({ "type": "auth_failed" })).await;
        return;
    };
    let supplied_token = value.get("token").and_then(Value::as_str).unwrap_or("");
    if value.get("type").and_then(Value::as_str) != Some("auth")
        || (REQUIRE_PAIRING && !token_matches(supplied_token, &state.token))
    {
        let _ = close_with(&mut sender, json!({ "type": "auth_failed" })).await;
        return;
    }

    let cwd = value
        .get("cwd")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or_else(|| state.home.clone());
    let Ok(cwd) = dunce::canonicalize(&cwd) else {
        let _ = close_with(
            &mut sender,
            json!({ "type": "error", "message": "项目目录不存在" }),
        )
        .await;
        return;
    };
    if !cwd.starts_with(&state.home) || !cwd.is_dir() {
        let _ = close_with(
            &mut sender,
            json!({ "type": "error", "message": "项目目录必须是 HOME 下的现有文件夹" }),
        )
        .await;
        return;
    }
    let requested_id = value.get("sessionId").and_then(Value::as_u64);
    let session_result = if let Some(id) = requested_id {
        state
            .sessions
            .get(id)
            .ok_or_else(|| anyhow::anyhow!("终端会话不存在"))
    } else {
        state.sessions.create(cwd)
    };
    let session = match session_result {
        Ok(session) => session,
        Err(error) => {
            eprintln!("无法创建本机终端：{error:#}");
            let _ = close_with(
                &mut sender,
                json!({ "type": "error", "message": "无法启动本机 shell" }),
            )
            .await;
            return;
        }
    };

    let (backlog, mut last_seq, mut events) = session.attach();
    if send_json(
        &mut sender,
        json!({ "type": "ready", "sessionId": session.id() }),
    )
    .await
    .is_err()
    {
        return;
    }
    if send_chunks(&mut sender, backlog).await.is_err() {
        return;
    }

    loop {
        tokio::select! {
            incoming = receiver.next() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    let Ok(value) = serde_json::from_str::<Value>(&text) else {
                        let _ = send_json(&mut sender, json!({ "type": "error", "message": "无效消息" })).await;
                        continue;
                    };
                    match value.get("type").and_then(Value::as_str) {
                        Some("input") => {
                            if let Some(data) = value.get("data").and_then(Value::as_str) {
                                let _ = session.write(data.as_bytes());
                            }
                        }
                        Some("resize") => {
                            if let (Some(cols), Some(rows)) = (
                                value.get("cols").and_then(Value::as_u64),
                                value.get("rows").and_then(Value::as_u64),
                            ) {
                                let _ = session.resize(
                                    cols.clamp(1, 500) as u16,
                                    rows.clamp(1, 200) as u16,
                                );
                            }
                        }
                        Some("end") => {
                            state.sessions.end(session.id());
                            let _ = close_with(&mut sender, json!({ "type": "ended" })).await;
                            return;
                        }
                        _ => {}
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                _ => {}
            },
            event = events.recv() => match event {
                Ok(SessionEvent::Output { seq, data }) => {
                    if seq > last_seq {
                        last_seq = seq;
                        if send_binary(&mut sender, data).await.is_err() {
                            return;
                        }
                    }
                }
                Ok(SessionEvent::Exited) => {
                    let _ = close_with(&mut sender, json!({ "type": "exited" })).await;
                    return;
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let (chunks, next_seq) = session.snapshot_since(last_seq);
                    if send_chunks(&mut sender, chunks).await.is_err() {
                        return;
                    }
                    last_seq = next_seq;
                }
                Err(broadcast::error::RecvError::Closed) => return,
            }
        }
    }
}

async fn send_json(
    sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    value: Value,
) -> Result<(), axum::Error> {
    sender.send(Message::Text(value.to_string().into())).await
}

async fn send_binary(
    sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    data: Vec<u8>,
) -> Result<(), axum::Error> {
    sender.send(Message::Binary(data.into())).await
}

async fn send_chunks(
    sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    chunks: Vec<HistoryChunk>,
) -> Result<(), axum::Error> {
    for chunk in chunks {
        send_binary(sender, chunk.data).await?;
    }
    Ok(())
}

async fn close_with(
    sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    value: Value,
) -> Result<(), axum::Error> {
    send_json(sender, value).await?;
    sender.close().await
}

fn token_matches(supplied: &str, expected: &str) -> bool {
    let supplied = supplied.as_bytes();
    let expected = expected.as_bytes();
    let length = supplied.len().max(expected.len());
    let mut difference = supplied.len() ^ expected.len();
    for index in 0..length {
        let left = supplied.get(index).copied().unwrap_or(0);
        let right = expected.get(index).copied().unwrap_or(0);
        difference |= usize::from(left ^ right);
    }
    difference == 0
}

fn is_allowed_origin(origin: &str) -> bool {
    let Some((scheme, rest)) = origin.split_once("://") else {
        return false;
    };
    if scheme != "http" && scheme != "https" {
        return false;
    }

    let authority = rest.split('/').next().unwrap_or_default();
    let host = if let Some(ipv6) = authority.strip_prefix('[') {
        ipv6.split(']').next().unwrap_or_default()
    } else {
        authority.split(':').next().unwrap_or_default()
    };

    host == "localhost"
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_loopback_browser_origins() {
        assert!(is_allowed_origin("http://127.0.0.1:5173"));
        assert!(is_allowed_origin("http://localhost:3000"));
        assert!(is_allowed_origin("http://[::1]:5173"));
    }

    #[test]
    fn rejects_remote_and_malformed_origins() {
        assert!(!is_allowed_origin("https://example.com"));
        assert!(!is_allowed_origin("null"));
        assert!(!is_allowed_origin("file:///tmp/index.html"));
    }

    #[test]
    fn compares_tokens_without_length_shortcuts() {
        assert!(token_matches("abc", "abc"));
        assert!(!token_matches("abc", "abd"));
        assert!(!token_matches("abc", "abcd"));
    }
}
