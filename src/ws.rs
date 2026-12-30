use std::{
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    time::Duration,
};

use axum::{
    extract::{
        ConnectInfo, State, WebSocketUpgrade,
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

use crate::{
    pairing::ClientRole,
    session::{
        HistoryChunk, SessionEvent, SessionInfo, SessionLifecycleEvent, SessionSnapshot,
        ViewportPriority,
    },
    state::{AppState, EndpointKind},
};

const AUTH_TIMEOUT: Duration = Duration::from_secs(10);
/// 发送 Close 帧后等待对端确认的最长时间，避免代理把回写的 Close 帧写到已关闭的 TCP 连接上。
const CLOSE_HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(500);

pub fn is_private_lan_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(address) => {
            address.is_private() || address.is_link_local() || address.is_loopback()
        }
        IpAddr::V6(_) => false,
    }
}

pub async fn websocket_handler(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(origin) = headers.get(ORIGIN).and_then(|value| value.to_str().ok()) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if !origin_matches_host(origin, &headers, &state) {
        return StatusCode::FORBIDDEN.into_response();
    }

    ws.on_upgrade(move |socket| handle_socket(socket, state, peer))
}

/// 远程页用独立的事件连接接收终端名称变化，不依赖当前是否附着某个 PTY。
pub async fn session_events_handler(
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

    ws.on_upgrade(move |socket| handle_session_events(socket, state))
}

#[cfg(test)]
pub fn request_host_allowed(headers: &HeaderMap, state: &AppState) -> bool {
    request_host_allowed_with_authority(headers, None, state)
}

pub fn request_host_allowed_with_authority(
    headers: &HeaderMap,
    authority: Option<&str>,
    state: &AppState,
) -> bool {
    if state.endpoint == EndpointKind::Public {
        let Some(config) = state.runtime.public.validated_config() else {
            return false;
        };
        return config.request_authority_port(headers, authority).is_some();
    }
    let Some(host) = request_authority(headers, authority) else {
        return false;
    };
    parse_authority(host)
        .is_some_and(|(host, port)| valid_port(port, state) && host_is_reachable(&host, state))
}

pub fn origin_matches_host(origin: &str, headers: &HeaderMap, state: &AppState) -> bool {
    origin_matches_host_with_authority(origin, headers, None, state)
}

pub fn origin_matches_host_with_authority(
    origin: &str,
    headers: &HeaderMap,
    authority: Option<&str>,
    state: &AppState,
) -> bool {
    if state.endpoint == EndpointKind::Public {
        let Some(config) = state.runtime.public.validated_config() else {
            return false;
        };
        let Some(request_port) = config.request_authority_port(headers, authority) else {
            return false;
        };
        return config.origin_matches_port(origin, request_port);
    }
    let Some((origin_host, origin_port, scheme)) = parse_origin(origin) else {
        return false;
    };
    if scheme != state.transport().scheme() || !valid_port(origin_port, state) {
        return false;
    }
    let Some(host) = request_authority(headers, authority) else {
        return false;
    };
    parse_authority(host).is_some_and(|(request_host, request_port)| {
        request_host == origin_host && request_port == origin_port
    })
}

fn request_authority<'a>(headers: &'a HeaderMap, authority: Option<&'a str>) -> Option<&'a str> {
    headers
        .get(HOST)
        .and_then(|value| value.to_str().ok())
        .or(authority)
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
    host.parse::<std::net::Ipv4Addr>()
        .ok()
        .map(|ip| ip.to_string())
}

fn valid_port(port: u16, state: &AppState) -> bool {
    match state.endpoint {
        EndpointKind::Local => port == state.runtime.local_port || port == state.runtime.dev_port,
        EndpointKind::Lan => port == state.runtime.lan_port,
        EndpointKind::Public => false,
    }
}

fn host_is_reachable(host: &str, state: &AppState) -> bool {
    if host == "localhost" {
        return state.endpoint == EndpointKind::Local;
    }
    let Ok(ip) = host.parse::<IpAddr>() else {
        return false;
    };
    match state.endpoint {
        EndpointKind::Local => matches!(ip, IpAddr::V4(address) if address.is_loopback()),
        EndpointKind::Lan => matches!(
            ip,
            IpAddr::V4(address) if address.is_loopback() || is_private_lan_address(ip)
        ),
        EndpointKind::Public => false,
    }
}

async fn handle_socket(socket: WebSocket, state: AppState, peer: SocketAddr) {
    let (mut sender, mut receiver) = socket.split();

    let auth_message = timeout(AUTH_TIMEOUT, receiver.next()).await;
    let Some(Ok(Message::Text(text))) = auth_message.ok().flatten() else {
        let _ = close_with(&mut sender, &mut receiver, json!({ "type": "auth_failed" })).await;
        return;
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        let _ = close_with(&mut sender, &mut receiver, json!({ "type": "auth_failed" })).await;
        return;
    };
    let supplied_token = value.get("token").and_then(Value::as_str).unwrap_or("");
    let Some(role) = state
        .runtime
        .pairing
        .authorize_for(supplied_token, state.endpoint)
    else {
        let _ = close_with(&mut sender, &mut receiver, json!({ "type": "auth_failed" })).await;
        return;
    };
    if value.get("type").and_then(Value::as_str) != Some("auth") {
        let _ = close_with(&mut sender, &mut receiver, json!({ "type": "auth_failed" })).await;
        return;
    }

    let _device_connection = (state.endpoint == EndpointKind::Lan).then(|| {
        state.runtime.connect_remote_device(
            peer.ip(),
            remote_device_kind(value.get("deviceKind").and_then(Value::as_str)),
        )
    });

    let can_manage_local = can_manage_local(role, state.endpoint);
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
            &mut receiver,
            json!({ "type": "error", "message": "终端创建请求无效" }),
        )
        .await;
        return;
    }
    let session = if let Some(id) = requested_id {
        let Some(session) = state.runtime.sessions.get(id) else {
            let _ = close_with(
                &mut sender,
                &mut receiver,
                json!({ "type": "session_missing", "message": "这个终端已结束，请刷新会话列表" }),
            )
            .await;
            return;
        };
        session
    } else {
        let cwd = value
            .get("cwd")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .unwrap_or_else(|| state.runtime.home.clone());
        let Ok(cwd) = dunce::canonicalize(&cwd) else {
            let _ = close_with(
                &mut sender,
                &mut receiver,
                json!({ "type": "error", "message": "项目目录不存在" }),
            )
            .await;
            return;
        };
        let allowed_path = if can_manage_local {
            state.runtime.is_local_project_path(&cwd)
        } else {
            state.runtime.is_remote_project(&cwd)
        };
        if !allowed_path || !cwd.is_dir() {
            let _ = close_with(
                &mut sender,
                &mut receiver,
                json!({ "type": "error", "message": "项目目录必须位于本机已授权目录，或属于当前打开的远程项目" }),
            )
            .await;
            return;
        }
        if !session_creation_allowed(&state, can_manage_local, &cwd) {
            let _ = close_with(
                &mut sender,
                &mut receiver,
                json!({
                    "type": "error",
                    "message": "只能在电脑当前打开的项目文件夹中新建终端",
                }),
            )
            .await;
            return;
        }
        let result = if let Some(request_id) = create_request_id {
            state.runtime.sessions.create_for_request(request_id, cwd)
        } else {
            state.runtime.sessions.create(cwd).map(Some)
        };
        match result {
            Ok(Some(session)) => session,
            Ok(None) => {
                let _ = close_with(
                    &mut sender,
                    &mut receiver,
                    json!({ "type": "session_missing", "message": "这个终端已结束，请从终端列表重新创建" }),
                )
                .await;
                return;
            }
            Err(error) => {
                eprintln!("无法创建本机终端：{error:#}");
                let _ = close_with(
                    &mut sender,
                    &mut receiver,
                    json!({ "type": "error", "message": "无法启动本机 shell" }),
                )
                .await;
                return;
            }
        }
    };

    let connection_id = state.runtime.sessions.next_connection_id();
    let viewport_priority = if can_manage_local {
        ViewportPriority::Local
    } else {
        ViewportPriority::Remote
    };
    let (backlog, mut last_seq, mut events) = session.attach();
    let (cols, rows) = session.viewport_size();
    let session_info = state.runtime.sessions.info(session.id());
    #[cfg(windows)]
    let pty = {
        let mut pty = json!({ "backend": "conpty" });
        if let Some(build_number) = crate::platform::windows::version::windows_build_number() {
            pty["buildNumber"] = json!(build_number);
        }
        pty
    };
    #[cfg(not(windows))]
    let pty = json!({ "backend": "native" });
    if send_json(
        &mut sender,
        json!({
            "type": "ready",
            "pty": pty,
            "shell": { "dialect": session.shell_dialect().as_str() },
            "epoch": state.runtime.sessions.epoch(),
            "sessionId": session.id(),
            "size": { "cols": cols, "rows": rows },
            "revision": session_info.as_ref().map(|info| info.revision),
            "session": session_info.as_ref().map(|info| session_payload(info, &state.runtime.home)),
        }),
    )
    .await
    .is_err()
    {
        session.detach(connection_id);
        return;
    }
    if send_chunks(&mut sender, backlog).await.is_err() {
        session.detach(connection_id);
        return;
    }

    let access_watch = endpoint_watch(&state);

    loop {
        tokio::select! {
            _endpoint_disabled = async {
                if let Some(receiver) = access_watch.as_ref() {
                    wait_until_disabled(receiver.clone()).await;
                } else {
                    std::future::pending::<()>().await;
                }
            }, if access_watch.is_some() => {
                let _ = close_with(
                    &mut sender,
                    &mut receiver,
                    endpoint_disabled_message(state.endpoint),
                ).await;
                break;
            }
            incoming = receiver.next() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    let Ok(value) = serde_json::from_str::<Value>(&text) else {
                        let _ = send_json(&mut sender, json!({ "type": "error", "message": "无效消息" })).await;
                        continue;
                    };
                    match value.get("type").and_then(Value::as_str) {
                        Some("input") => {
                            if let Some(data) = value.get("data").and_then(Value::as_str)
                                && session.write(data.as_bytes()).is_err()
                            {
                                let _ = send_json(&mut sender, json!({ "type": "input_rejected" })).await;
                            }
                        }
                        Some("resize") => {
                            if let (Some(cols), Some(rows)) = (
                                value.get("cols").and_then(Value::as_u64),
                                value.get("rows").and_then(Value::as_u64),
                            ) && session.set_viewport(
                                connection_id,
                                viewport_priority,
                                cols.clamp(1, 500) as u16,
                                rows.clamp(1, 200) as u16,
                            ).is_err() {
                                let _ = send_json(&mut sender, json!({ "type": "resize_rejected" })).await;
                            }
                        }
                        Some("heartbeat") => {}
                        Some("end") if can_manage_local => {
                            state.runtime.sessions.end(session.id());
                            let _ = close_with(&mut sender, &mut receiver, json!({ "type": "ended" })).await;
                            break;
                        }
                        Some("end") => {
                            let _ = send_json(&mut sender, json!({ "type": "error", "message": "远程终端不能结束会话" })).await;
                        }
                        _ => {}
                    }
                }
                Some(Ok(Message::Close(_))) => {
                    // 回写 Close 确认帧，避免浏览器或开发代理等待关闭握手超时。
                    let _ = sender.close().await;
                    break;
                }
                None | Some(Err(_)) => break,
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
                Ok(SessionEvent::Resized { cols, rows }) => {
                    if send_json(&mut sender, json!({ "type": "size", "cols": cols, "rows": rows })).await.is_err() {
                        break;
                    }
                }
                Ok(SessionEvent::Exited) => {
                    let _ = close_with(&mut sender, &mut receiver, json!({ "type": "exited" })).await;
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
    session.detach(connection_id);
}

async fn handle_session_events(socket: WebSocket, state: AppState) {
    let (mut sender, mut receiver) = socket.split();

    let auth_message = timeout(AUTH_TIMEOUT, receiver.next()).await;
    let Some(Ok(Message::Text(text))) = auth_message.ok().flatten() else {
        let _ = close_with(&mut sender, &mut receiver, json!({ "type": "auth_failed" })).await;
        return;
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        let _ = close_with(&mut sender, &mut receiver, json!({ "type": "auth_failed" })).await;
        return;
    };
    let supplied_token = value.get("token").and_then(Value::as_str).unwrap_or("");
    if value.get("type").and_then(Value::as_str) != Some("auth")
        || state
            .runtime
            .pairing
            .authorize_for(supplied_token, state.endpoint)
            .is_none()
    {
        let _ = close_with(&mut sender, &mut receiver, json!({ "type": "auth_failed" })).await;
        return;
    }

    // 先订阅再取快照，保证快照和后续增量之间不存在空隙；重复到达的旧修订由客户端幂等忽略。
    let (mut updates, snapshot) = state.runtime.sessions.subscribe_and_snapshot();
    let access_watch = endpoint_watch(&state);
    if send_json(&mut sender, json!({ "type": "ready" }))
        .await
        .is_err()
        || send_session_snapshot(&mut sender, &state, &snapshot)
            .await
            .is_err()
    {
        return;
    }

    loop {
        tokio::select! {
            _endpoint_disabled = async {
                if let Some(receiver) = access_watch.as_ref() {
                    wait_until_disabled(receiver.clone()).await;
                } else {
                    std::future::pending::<()>().await;
                }
            }, if access_watch.is_some() => {
                let _ = close_with(
                    &mut sender,
                    &mut receiver,
                    endpoint_disabled_message(state.endpoint),
                ).await;
                break;
            }
            incoming = receiver.next() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    let Ok(value) = serde_json::from_str::<Value>(&text) else {
                        continue;
                    };
                    match value.get("type").and_then(Value::as_str) {
                        Some("heartbeat") => {
                            let _ = send_json(&mut sender, json!({ "type": "heartbeat" })).await;
                        }
                        Some("resync") => {
                            let latest = state.runtime.sessions.snapshot();
                            if send_session_snapshot(&mut sender, &state, &latest).await.is_err() {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                Some(Ok(Message::Close(_))) => {
                    // 回写 Close 确认帧，避免浏览器或开发代理等待关闭握手超时。
                    let _ = sender.close().await;
                    break;
                }
                None | Some(Err(_)) => break,
                _ => {}
            },
            update = updates.recv() => match update {
                Ok(event) => {
                    if send_session_lifecycle_event(&mut sender, &state, &event).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    // 广播缓冲溢出时直接发最新全量快照，不要求客户端理解丢失了多少事件。
                    let latest = state.runtime.sessions.snapshot();
                    if send_session_snapshot(&mut sender, &state, &latest).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
        }
    }
}

async fn send_session_snapshot(
    sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    state: &AppState,
    snapshot: &SessionSnapshot,
) -> Result<(), axum::Error> {
    let sessions: Vec<Value> = snapshot
        .sessions
        .iter()
        .map(|session| session_payload(session, &state.runtime.home))
        .collect();
    send_json(
        sender,
        json!({
            "type": "session_snapshot",
            "epoch": snapshot.epoch,
            "revision": snapshot.revision,
            "sessions": sessions,
        }),
    )
    .await
}

async fn send_session_lifecycle_event(
    sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    state: &AppState,
    event: &SessionLifecycleEvent,
) -> Result<(), axum::Error> {
    match event {
        SessionLifecycleEvent::Upsert { revision, session } => {
            send_json(
                sender,
                json!({
                    "type": "session_upsert",
                    "epoch": state.runtime.sessions.epoch(),
                    "revision": revision,
                    "session": session_payload(session, &state.runtime.home),
                }),
            )
            .await
        }
        SessionLifecycleEvent::Removed {
            revision,
            session_id,
        } => {
            send_json(
                sender,
                json!({
                    "type": "session_removed",
                    "epoch": state.runtime.sessions.epoch(),
                    "revision": revision,
                    "sessionId": session_id,
                }),
            )
            .await
        }
    }
}

fn session_payload(session: &SessionInfo, home: &Path) -> Value {
    json!({
        "id": session.id,
        "label": session.label,
        "labelSource": session.label_source.as_str(),
        "directory": session_directory(&session.cwd, home),
        "projectPath": session.cwd.to_string_lossy(),
        "status": "online",
        "revision": session.revision,
        "createRequestId": session.create_request_id,
    })
}

fn session_directory(path: &Path, home: &Path) -> String {
    if path == home {
        return if cfg!(windows) {
            "%USERPROFILE%".to_string()
        } else {
            "$HOME".to_string()
        };
    }
    path.strip_prefix(home)
        .ok()
        .and_then(Path::file_name)
        .or_else(|| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "%USERPROFILE%".to_string()
            } else {
                "$HOME".to_string()
            }
        })
}

fn remote_device_kind(value: Option<&str>) -> &'static str {
    match value {
        Some("phone") => "phone",
        Some("tablet") => "tablet",
        _ => "computer",
    }
}

fn can_manage_local(role: ClientRole, endpoint: EndpointKind) -> bool {
    role == ClientRole::Local && endpoint == EndpointKind::Local
}

fn endpoint_watch(state: &AppState) -> Option<tokio::sync::watch::Receiver<bool>> {
    match state.endpoint {
        EndpointKind::Local => None,
        EndpointKind::Lan => Some(state.runtime.lan.subscribe()),
        EndpointKind::Public => Some(state.runtime.public.subscribe()),
    }
}

async fn wait_until_disabled(mut receiver: tokio::sync::watch::Receiver<bool>) {
    loop {
        if !*receiver.borrow() || receiver.changed().await.is_err() {
            return;
        }
    }
}

fn endpoint_disabled_message(endpoint: EndpointKind) -> Value {
    match endpoint {
        EndpointKind::Lan => {
            json!({ "type": "lan_disabled", "message": "电脑已关闭局域网访问" })
        }
        EndpointKind::Public => {
            json!({ "type": "public_disabled", "message": "电脑已关闭公网访问" })
        }
        EndpointKind::Local => json!({ "type": "auth_failed" }),
    }
}

/// 远程设备可在电脑当前打开的项目里新建终端，但不能自行指定 HOME 下任意目录。
fn session_creation_allowed(state: &AppState, can_manage_local: bool, cwd: &Path) -> bool {
    if can_manage_local {
        return true;
    }
    matches!(state.endpoint, EndpointKind::Lan | EndpointKind::Public)
        && state.runtime.is_remote_project(cwd)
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
    receiver: &mut futures_util::stream::SplitStream<WebSocket>,
    value: Value,
) -> Result<(), axum::Error> {
    send_json(sender, value).await?;
    sender.close().await?;
    // 完成 WebSocket 关闭握手：继续读完对端回写的 Close 帧再释放连接。
    // 直接 drop 会让 Node/Vite 开发代理把客户端回写转发到已关闭的上游 socket，打印 writeAfterFIN。
    let _ = timeout(CLOSE_HANDSHAKE_TIMEOUT, async {
        while let Some(Ok(message)) = receiver.next().await {
            if matches!(message, Message::Close(_)) {
                break;
            }
        }
    })
    .await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv6_is_rejected_for_lan_addresses_hosts_and_origins() {
        let lan_state = state(EndpointKind::Lan);
        let mut headers = HeaderMap::new();
        headers.insert(HOST, "[fd00::1]:3443".parse().unwrap());
        assert!(!is_private_lan_address("fd00::1".parse().unwrap()));
        assert!(!request_host_allowed(&headers, &lan_state));
        assert!(!origin_matches_host(
            "https://[fd00::1]:3443",
            &headers,
            &lan_state
        ));

        let local = state(EndpointKind::Local);
        let mut local_headers = HeaderMap::new();
        local_headers.insert(HOST, "[::1]:3000".parse().unwrap());
        assert!(!request_host_allowed(&local_headers, &local));
        assert!(!origin_matches_host(
            "http://[::1]:3000",
            &local_headers,
            &local
        ));
    }
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };

    use crate::{
        pairing::PairingManager,
        public_access::PublicAccessConfig,
        session::{SessionManager, ShellSpec},
        state::{OpenProject, Runtime, RuntimeConfig, Transport},
    };

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(1);

    fn state(endpoint: EndpointKind) -> AppState {
        state_with_transports(endpoint, Transport::Http, Transport::Https)
    }

    fn state_with_transport(endpoint: EndpointKind, transport: Transport) -> AppState {
        state_with_transports(endpoint, transport, transport)
    }

    fn state_with_transports(
        endpoint: EndpointKind,
        local_transport: Transport,
        lan_transport: Transport,
    ) -> AppState {
        let home = dunce::canonicalize(std::env::temp_dir()).unwrap();
        let config = std::env::temp_dir().join(format!(
            "myserver-ws-test-{}-{}",
            std::process::id(),
            NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let runtime = Arc::new(Runtime::new(RuntimeConfig {
            relay_token: None,
            pairing: PairingManager::new("12345".into()),
            sessions: Arc::new(SessionManager::new(ShellSpec {
                program: crate::platform::shell::resolve_shells(None)
                    .selected
                    .unwrap()
                    .program
                    .to_string_lossy()
                    .into_owned(),
                home: home.clone(),
            })),
            home,
            config_dir: config,
            tls: None,
            local_transport,
            lan_transport,
            local_port: 3000,
            dev_port: 8888,
            web_root: PathBuf::from("frontend/dist"),
        }));
        AppState { runtime, endpoint }
    }

    #[test]
    fn http2_authority_is_accepted_without_a_host_header() {
        let local = state(EndpointKind::Local);
        assert!(request_host_allowed_with_authority(
            &HeaderMap::new(),
            Some("127.0.0.1:3000"),
            &local
        ));
        let lan = state(EndpointKind::Lan);
        assert!(request_host_allowed_with_authority(
            &HeaderMap::new(),
            Some("192.168.1.2:3443"),
            &lan
        ));
        assert!(!request_host_allowed_with_authority(
            &HeaderMap::new(),
            Some("example.com:3443"),
            &lan
        ));
    }

    #[test]
    fn remote_device_kind_accepts_only_known_client_groups() {
        assert_eq!(remote_device_kind(Some("phone")), "phone");
        assert_eq!(remote_device_kind(Some("tablet")), "tablet");
        assert_eq!(remote_device_kind(Some("computer")), "computer");
        assert_eq!(remote_device_kind(Some("unknown")), "computer");
        assert_eq!(remote_device_kind(None), "computer");
    }

    #[test]
    fn local_capabilities_require_both_a_local_token_and_the_local_listener() {
        assert!(can_manage_local(ClientRole::Local, EndpointKind::Local));
        assert!(!can_manage_local(ClientRole::Local, EndpointKind::Lan));
        assert!(!can_manage_local(ClientRole::Remote, EndpointKind::Local));
        assert!(!can_manage_local(ClientRole::Remote, EndpointKind::Lan));
    }

    #[test]
    fn remote_session_creation_is_limited_to_open_projects_or_live_project_directories() {
        let state = state(EndpointKind::Lan);
        let project_root = state.runtime.home.join(format!(
            "myserver-ws-projects-{}-{}",
            std::process::id(),
            NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed),
        ));
        let open_project = project_root.join("open-project");
        let other_project = project_root.join("other-project");
        std::fs::create_dir_all(&open_project).unwrap();
        std::fs::create_dir_all(&other_project).unwrap();
        state.runtime.replace_open_projects(vec![OpenProject {
            path: open_project.clone(),
            name: "open-project".into(),
            active: true,
        }]);

        assert!(session_creation_allowed(&state, false, &open_project));
        assert!(!session_creation_allowed(&state, false, &other_project));
        assert!(session_creation_allowed(&state, true, &other_project));

        let session = state
            .runtime
            .sessions
            .create(other_project.clone())
            .unwrap();
        assert!(session_creation_allowed(&state, false, &other_project));
        session.end();
        let _ = std::fs::remove_dir_all(&project_root);
    }

    #[test]
    fn public_sessions_reuse_the_existing_remote_project_allowlist() {
        let public = state(EndpointKind::Public);
        let project = public.runtime.home.join(format!(
            "myserver-public-project-{}-{}",
            std::process::id(),
            NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed),
        ));
        let private_project = project.with_file_name(format!(
            "{}-private",
            project.file_name().unwrap().to_string_lossy()
        ));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&private_project).unwrap();
        public.runtime.replace_open_projects(vec![OpenProject {
            path: project.clone(),
            name: "public-project".into(),
            active: true,
        }]);
        assert!(session_creation_allowed(&public, false, &project));
        assert!(!session_creation_allowed(&public, false, &private_project));

        let session = public.runtime.sessions.create(project.clone()).unwrap();
        let attached = public.runtime.sessions.get(session.id()).unwrap();
        assert_eq!(attached.id(), session.id());
        assert_eq!(public.runtime.sessions.alive_sessions().len(), 1);
        assert!(public.runtime.is_remote_project(attached.cwd()));
        session.end();
        let _ = std::fs::remove_dir_all(&project);
        let _ = std::fs::remove_dir_all(&private_project);
    }

    #[test]
    fn public_host_and_origin_match_only_the_configured_https_origin() {
        let public = state(EndpointKind::Public);
        public
            .runtime
            .public
            .update_config(PublicAccessConfig {
                address: "remote.example".into(),
                enabled: true,
            })
            .unwrap();
        for (host, origin) in [
            ("remote.example", "https://remote.example"),
            ("remote.example:443", "https://remote.example:443"),
            ("remote.example:3397", "https://remote.example:3397"),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(HOST, host.parse().unwrap());
            assert!(
                origin_matches_host(origin, &headers, &public),
                "{host} {origin}"
            );
            assert!(request_host_allowed(&headers, &public), "{host}");
        }

        let mut direct_headers = HeaderMap::new();
        direct_headers.insert(HOST, "remote.example:3397".parse().unwrap());
        assert!(!origin_matches_host(
            "https://attacker.example:3397",
            &direct_headers,
            &public
        ));
        assert!(!origin_matches_host(
            "http://remote.example:3397",
            &direct_headers,
            &public
        ));
        assert!(!origin_matches_host(
            "https://remote.example",
            &direct_headers,
            &public
        ));
        assert!(!request_host_allowed_with_authority(
            &direct_headers,
            Some("remote.example:3398"),
            &public
        ));

        let mut proxied_headers = HeaderMap::new();
        proxied_headers.insert(HOST, "remote.example".parse().unwrap());
        assert!(!origin_matches_host(
            "https://remote.example:3397",
            &proxied_headers,
            &public
        ));

        let mut duplicate_host = HeaderMap::new();
        duplicate_host.append(HOST, "remote.example".parse().unwrap());
        duplicate_host.append(HOST, "remote.example".parse().unwrap());
        assert!(!request_host_allowed(&duplicate_host, &public));
    }

    #[tokio::test]
    async fn public_endpoint_watch_releases_connected_handlers_when_disabled() {
        let public = state(EndpointKind::Public);
        public.runtime.public.set_enabled(true);
        let watcher = endpoint_watch(&public).unwrap();
        let close_task = tokio::spawn(wait_until_disabled(watcher));
        public.runtime.public.set_enabled(false);
        tokio::time::timeout(Duration::from_millis(100), close_task)
            .await
            .unwrap()
            .unwrap();
    }

    #[test]
    fn local_endpoint_accepts_only_same_host_http_origins_by_default() {
        let state = state(EndpointKind::Local);
        let mut headers = HeaderMap::new();
        headers.insert(HOST, "127.0.0.1:3000".parse().unwrap());
        assert!(origin_matches_host(
            "http://127.0.0.1:3000",
            &headers,
            &state
        ));
        assert!(!origin_matches_host(
            "https://127.0.0.1:3000",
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
    fn lan_endpoint_accepts_only_same_host_https_origins_by_default() {
        let state = state(EndpointKind::Lan);
        let mut headers = HeaderMap::new();
        headers.insert(HOST, "192.168.1.2:3443".parse().unwrap());
        assert!(origin_matches_host(
            "https://192.168.1.2:3443",
            &headers,
            &state
        ));
        assert!(!origin_matches_host(
            "http://192.168.1.2:3443",
            &headers,
            &state
        ));
        assert!(!origin_matches_host(
            "https://example.com:3443",
            &headers,
            &state
        ));
    }

    #[test]
    fn local_https_origin_is_accepted_only_when_local_https_is_configured() {
        let state = state_with_transport(EndpointKind::Local, Transport::Https);
        let mut headers = HeaderMap::new();
        headers.insert(HOST, "127.0.0.1:3000".parse().unwrap());
        assert!(origin_matches_host(
            "https://127.0.0.1:3000",
            &headers,
            &state
        ));
        assert!(!origin_matches_host(
            "http://127.0.0.1:3000",
            &headers,
            &state
        ));
    }

    #[test]
    fn rejects_missing_origin_and_unreachable_hosts() {
        let state = state(EndpointKind::Lan);
        assert!(!request_host_allowed(&HeaderMap::new(), &state));
        for host in [
            "example.com:3443",
            "8.8.8.8:3443",
            "192.168.1.2:3001",
            "192.168.1.2:3000",
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(HOST, host.parse().unwrap());
            assert!(!request_host_allowed(&headers, &state));
        }
        let mut headers = HeaderMap::new();
        headers.insert(HOST, "192.168.1.2:3443".parse().unwrap());
        assert!(request_host_allowed(&headers, &state));
    }

    #[test]
    fn attaching_an_existing_session_does_not_create_another_shell() {
        let state = state(EndpointKind::Local);
        let manager = &state.runtime.sessions;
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
    fn any_attached_client_can_write_without_remote_clients_shrinking_the_local_viewport() {
        let state = state(EndpointKind::Local);
        let session = state.runtime.sessions.create(std::env::temp_dir()).unwrap();

        assert_eq!(session.viewport_size(), (100, 32));
        assert!(session.write(b"printf 'remote-input-ok\\n'\n").is_ok());

        session
            .set_viewport(10, ViewportPriority::Local, 120, 40)
            .unwrap();
        assert_eq!(session.viewport_size(), (120, 40));
        session
            .set_viewport(11, ViewportPriority::Remote, 48, 24)
            .unwrap();
        assert_eq!(session.viewport_size(), (120, 40));

        // 手机接入不会改变本机 Codex CLI 的高度；本机视口变化仍可正常生效。
        session
            .set_viewport(10, ViewportPriority::Local, 160, 50)
            .unwrap();
        assert_eq!(session.viewport_size(), (160, 50));

        // 本机连接断开后，远端尺寸才会接管共享 PTY。
        session.detach(10);
        assert_eq!(session.viewport_size(), (48, 24));
        session.detach(11);
        assert_eq!(session.viewport_size(), (48, 24));
        session.end();
    }
}
