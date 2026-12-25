use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use axum::{
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{
        HeaderMap, StatusCode,
        header::{HOST, ORIGIN},
    },
    response::{IntoResponse, Response},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio::time::timeout;
use url::Url;

use crate::session::{ControlState, HistoryChunk, SessionEvent, SessionManager};

const AUTH_TIMEOUT: Duration = Duration::from_secs(10);

pub fn bind_is_allowed(ip: IpAddr) -> bool {
    ip.is_loopback() || ip.is_unspecified() || is_private_lan_address(ip)
}

#[derive(Clone)]
pub struct AppState {
    pub token: Arc<str>,
    pub sessions: Arc<SessionManager>,
    pub home: PathBuf,
    pub listen: SocketAddr,
}

pub async fn websocket_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(origin) = headers.get(ORIGIN).and_then(|value| value.to_str().ok()) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if !origin_matches_host(origin, &headers, &state) {
        return StatusCode::FORBIDDEN.into_response();
    }

    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

pub fn request_host_allowed(headers: &HeaderMap, state: &AppState) -> bool {
    let Some(host) = headers.get(HOST).and_then(|value| value.to_str().ok()) else {
        return false;
    };
    parse_authority(host).is_some_and(|(host, port)| {
        valid_port(port, state) && host_is_reachable(&host, state.listen.ip())
    })
}

pub fn origin_matches_host(origin: &str, headers: &HeaderMap, state: &AppState) -> bool {
    let Some((origin_host, origin_port, scheme)) = parse_origin(origin) else {
        return false;
    };
    if scheme != "http" || !valid_port(origin_port, state) {
        return false;
    }
    let Some(host) = headers.get(HOST).and_then(|value| value.to_str().ok()) else {
        return false;
    };
    parse_authority(host).is_some_and(|(request_host, request_port)| {
        request_host == origin_host && request_port == origin_port
    })
}

fn parse_origin(origin: &str) -> Option<(String, u16, String)> {
    let url = Url::parse(origin).ok()?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    Some((
        normalize_host(url.host_str()?)?,
        url.port_or_known_default()?,
        url.scheme().to_string(),
    ))
}

fn parse_authority(authority: &str) -> Option<(String, u16)> {
    let url = Url::parse(&format!("http://{authority}")).ok()?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    Some((
        normalize_host(url.host_str()?)?,
        url.port_or_known_default()?,
    ))
}

fn normalize_host(host: &str) -> Option<String> {
    if host.eq_ignore_ascii_case("localhost") {
        return Some("localhost".to_string());
    }
    host.parse::<IpAddr>().ok().map(|ip| ip.to_string())
}

fn valid_port(port: u16, state: &AppState) -> bool {
    port == state.listen.port() || (state.listen.ip().is_loopback() && port == 8888)
}

fn host_is_reachable(host: &str, bind_ip: IpAddr) -> bool {
    if host == "localhost" {
        return bind_ip.is_loopback() || bind_ip.is_unspecified();
    }
    let Ok(ip) = host.parse::<IpAddr>() else {
        return false;
    };
    if bind_ip.is_unspecified() {
        return ip.is_loopback() || is_private_lan_address(ip);
    }
    ip == bind_ip
}

fn is_private_lan_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(address) => {
            address.is_private() || address.is_link_local() || address.is_loopback()
        }
        IpAddr::V6(address) => address.is_loopback() || (address.segments()[0] & 0xfe00) == 0xfc00,
    }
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
        || !token_matches(supplied_token, &state.token)
    {
        let _ = close_with(&mut sender, json!({ "type": "auth_failed" })).await;
        return;
    }

    let client_kind = match value.get("clientKind").and_then(Value::as_str) {
        Some("remote") => "remote",
        _ => "desktop",
    };
    let client_name = if client_kind == "remote" {
        "远程设备"
    } else {
        "本机工作台"
    };
    let requested_id = value.get("sessionId").and_then(Value::as_u64);
    let create_request_id = value.get("createRequestId").and_then(Value::as_str);
    if create_request_id.is_some_and(|id| {
        id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    }) {
        let _ = close_with(
            &mut sender,
            json!({ "type": "error", "message": "终端创建请求无效" }),
        )
        .await;
        return;
    }
    let session = if let Some(id) = requested_id {
        let Some(session) = state.sessions.get(id) else {
            let _ = close_with(
                &mut sender,
                json!({ "type": "session_missing", "message": "这个终端已结束，请刷新会话列表" }),
            )
            .await;
            return;
        };
        session
    } else {
        if client_kind == "remote" {
            let _ = close_with(
                &mut sender,
                json!({ "type": "session_missing", "message": "请先从在线终端列表选择会话" }),
            )
            .await;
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
        let result = if let Some(request_id) = create_request_id {
            state.sessions.create_for_request(request_id, cwd)
        } else {
            state.sessions.create(cwd).map(Some)
        };
        match result {
            Ok(Some(session)) => session,
            Ok(None) => {
                let _ = close_with(
                    &mut sender,
                    json!({ "type": "session_missing", "message": "这个终端已结束，请从终端列表重新创建" }),
                )
                .await;
                return;
            }
            Err(error) => {
                eprintln!("无法创建本机终端：{error:#}");
                let _ = close_with(
                    &mut sender,
                    json!({ "type": "error", "message": "无法启动本机 shell" }),
                )
                .await;
                return;
            }
        }
    };

    let connection_id = state.sessions.next_connection_id();
    let (backlog, mut last_seq, mut events) = session.attach();
    session.acquire_control(connection_id, client_name);
    if send_json(
        &mut sender,
        json!({
            "type": "ready",
            "sessionId": session.id(),
            "control": control_state_json(&session.control_state(), connection_id),
        }),
    )
    .await
    .is_err()
    {
        session.release_control(connection_id);
        return;
    }
    if send_chunks(&mut sender, backlog).await.is_err() {
        session.release_control(connection_id);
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
                            if let Some(data) = value.get("data").and_then(Value::as_str)
                                && session.write(connection_id, data.as_bytes()).is_err()
                            {
                                let _ = send_json(&mut sender, json!({ "type": "input_rejected" })).await;
                            }
                        }
                        Some("resize") => {
                            if let (Some(cols), Some(rows)) = (
                                value.get("cols").and_then(Value::as_u64),
                                value.get("rows").and_then(Value::as_u64),
                            ) && session.resize(
                                connection_id,
                                cols.clamp(1, 500) as u16,
                                rows.clamp(1, 200) as u16,
                            ).is_err() {
                                let _ = send_json(&mut sender, json!({ "type": "resize_rejected" })).await;
                            }
                        }
                        Some("request_control") => {
                            let _ = session.request_control(connection_id, client_name);
                        }
                        Some("control_response") => {
                            if let (Some(requester), Some(approved)) = (
                                value.get("requesterId").and_then(Value::as_u64),
                                value.get("approved").and_then(Value::as_bool),
                            ) {
                                session.resolve_control(connection_id, requester, approved);
                            }
                        }
                        Some("release_control") => session.release_control(connection_id),
                        Some("end") if client_kind == "desktop" => {
                            state.sessions.end(session.id());
                            let _ = close_with(&mut sender, json!({ "type": "ended" })).await;
                            break;
                        }
                        Some("end") => {
                            let _ = send_json(&mut sender, json!({ "type": "error", "message": "远程终端不能结束会话" })).await;
                        }
                        _ => {}
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            },
            event = events.recv() => match event {
                Ok(SessionEvent::Output { seq, data }) => {
                    if seq > last_seq {
                        last_seq = seq;
                        if send_binary(&mut sender, data).await.is_err() {
                            break;
                        }
                    }
                }
                Ok(SessionEvent::ControlChanged { owner, pending, resolved }) => {
                    let control = ControlState { owner, pending };
                    if send_json(&mut sender, control_state_json(&control, connection_id)).await.is_err() {
                        break;
                    }
                    if let Some((requester_id, approved)) = resolved
                        && requester_id == connection_id
                        && !approved
                    {
                        let _ = send_json(&mut sender, json!({ "type": "control_denied" })).await;
                    }
                }
                Ok(SessionEvent::Exited) => {
                    let _ = close_with(&mut sender, json!({ "type": "exited" })).await;
                    break;
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let (chunks, next_seq) = session.snapshot_since(last_seq);
                    if send_chunks(&mut sender, chunks).await.is_err() {
                        break;
                    }
                    last_seq = next_seq;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    }
    session.release_control(connection_id);
}

fn control_state_json(control: &ControlState, connection_id: u64) -> Value {
    json!({
        "type": "control_state",
        "ownerName": control.owner.as_ref().map(|(_, name)| name),
        "youControl": control.owner.as_ref().is_some_and(|(owner, _)| *owner == connection_id),
        "requestPending": control.pending.as_ref().is_some_and(|(requester, _)| *requester == connection_id),
        "pendingName": control.pending.as_ref().map(|(_, name)| name),
        "pendingConnectionId": control.pending.as_ref().map(|(requester, _)| requester),
    })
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

pub fn token_matches(supplied: &str, expected: &str) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn state(listen: &str) -> AppState {
        AppState {
            token: Arc::from("pair-secret"),
            sessions: Arc::new(SessionManager::new(crate::session::ShellSpec {
                program: "/bin/sh".into(),
                home: PathBuf::from("/tmp"),
            })),
            home: PathBuf::from("/tmp"),
            listen: listen.parse().unwrap(),
        }
    }

    #[test]
    fn accepts_only_matching_same_host_origins_for_bound_service() {
        let state = state("127.0.0.1:3000");
        let mut headers = HeaderMap::new();
        headers.insert(HOST, "127.0.0.1:3000".parse().unwrap());
        assert!(origin_matches_host(
            "http://127.0.0.1:3000",
            &headers,
            &state
        ));
        assert!(!origin_matches_host(
            "http://example.com:3000",
            &headers,
            &state
        ));
        assert!(!origin_matches_host(
            "http://127.0.0.1:3001",
            &headers,
            &state
        ));
        assert!(!origin_matches_host("null", &headers, &state));
        assert!(!origin_matches_host(
            "file:///tmp/index.html",
            &headers,
            &state
        ));
    }

    #[test]
    fn rejects_missing_origin_and_unreachable_hosts() {
        let state = state("0.0.0.0:3000");
        assert!(!request_host_allowed(&HeaderMap::new(), &state));
        for host in ["example.com:3000", "8.8.8.8:3000", "192.168.1.2:3001"] {
            let mut headers = HeaderMap::new();
            headers.insert(HOST, host.parse().unwrap());
            assert!(!request_host_allowed(&headers, &state));
        }
        let mut headers = HeaderMap::new();
        headers.insert(HOST, "192.168.1.2:3000".parse().unwrap());
        assert!(request_host_allowed(&headers, &state));
    }

    #[test]
    fn compares_pairing_tokens_without_length_shortcuts() {
        assert!(token_matches("abc", "abc"));
        assert!(!token_matches("abc", "abd"));
        assert!(!token_matches("abc", "abcd"));
    }

    #[test]
    #[cfg(unix)]
    fn attaching_an_existing_session_does_not_create_another_shell() {
        let manager = SessionManager::new(crate::session::ShellSpec {
            program: "/bin/sh".into(),
            home: std::env::temp_dir(),
        });
        let session = manager.create(std::env::temp_dir()).unwrap();
        let id = session.id();
        let attached = manager.get(id).unwrap();
        let (backlog, _, _events) = attached.attach();
        assert_eq!(attached.id(), id);
        assert_eq!(manager.alive_sessions().len(), 1);
        assert!(manager.get(id + 100).is_none());
        assert!(backlog.iter().map(|chunk| chunk.data.len()).sum::<usize>() <= 128 * 1024);
        session.end();
    }

    #[test]
    #[cfg(unix)]
    fn only_the_control_owner_can_write_or_resize_and_release_unlocks_the_session() {
        let manager = SessionManager::new(crate::session::ShellSpec {
            program: "/bin/sh".into(),
            home: std::env::temp_dir(),
        });
        let session = manager.create(std::env::temp_dir()).unwrap();

        assert!(session.acquire_control(10, "本机工作台"));
        assert!(!session.acquire_control(11, "远程设备"));
        assert!(session.write(11, b"echo rejected\n").is_err());
        assert!(session.resize(11, 40, 12).is_err());
        assert_eq!(session.request_control(11, "远程设备"), Some(10));
        assert!(session.resolve_control(10, 11, true));
        assert!(
            session
                .write(10, b"echo rejected-after-transfer\n")
                .is_err()
        );
        assert!(session.resize(10, 80, 24).is_err());
        assert!(
            session
                .write(11, b"printf 'remote-control-ok\\n'\n")
                .is_ok()
        );
        assert!(session.resize(11, 40, 12).is_ok());

        session.release_control(11);
        assert!(session.control_state().owner.is_none());
        assert!(session.acquire_control(12, "另一台设备"));
        session.end();
    }
}
