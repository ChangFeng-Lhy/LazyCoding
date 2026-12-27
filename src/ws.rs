use std::{
    net::IpAddr,
    path::PathBuf,
    time::{Duration, Instant},
};

use axum::{
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{
        HeaderMap, StatusCode,
        header::{HOST, ORIGIN, USER_AGENT},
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
    session::{ControlState, HistoryChunk, SessionEvent},
    state::{AppState, EndpointKind, LanRuntime},
};

const AUTH_TIMEOUT: Duration = Duration::from_secs(10);
const CONTROL_HEARTBEAT_CHECK: Duration = Duration::from_secs(5);
const CONTROL_IDLE_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeviceKind {
    Phone,
    Tablet,
    Computer,
}

impl DeviceKind {
    fn from_client(value: &str) -> Option<Self> {
        match value {
            "phone" => Some(Self::Phone),
            "tablet" => Some(Self::Tablet),
            "computer" => Some(Self::Computer),
            _ => None,
        }
    }

    fn from_headers(headers: &HeaderMap) -> Self {
        let user_agent = headers
            .get(USER_AGENT)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("");
        let mobile_hint = headers
            .get("sec-ch-ua-mobile")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| match value.trim() {
                "?1" => Some(true),
                "?0" => Some(false),
                _ => None,
            });
        let platform = headers
            .get("sec-ch-ua-platform")
            .and_then(|value| value.to_str().ok());
        detect_device_kind(user_agent, mobile_hint, platform)
    }

    fn display_name(self) -> &'static str {
        match self {
            Self::Phone => "手机",
            Self::Tablet => "平板",
            Self::Computer => "电脑",
        }
    }
}

fn detect_device_kind(
    user_agent: &str,
    mobile_hint: Option<bool>,
    platform_hint: Option<&str>,
) -> DeviceKind {
    let user_agent = user_agent.to_ascii_lowercase();
    let platform = platform_hint
        .unwrap_or("")
        .trim_matches('"')
        .to_ascii_lowercase();

    if user_agent.contains("ipad") {
        return DeviceKind::Tablet;
    }
    if user_agent.contains("iphone")
        || user_agent.contains("ipod")
        || user_agent.contains("windows phone")
        || user_agent.contains("iemobile")
        || user_agent.contains("blackberry")
    {
        return DeviceKind::Phone;
    }

    let android = user_agent.contains("android") || platform == "android";
    if android {
        if mobile_hint == Some(true) || user_agent.contains("mobile") || user_agent.contains("mobi")
        {
            return DeviceKind::Phone;
        }
        return DeviceKind::Tablet;
    }

    if mobile_hint == Some(true) || user_agent.contains("mobi") {
        return DeviceKind::Phone;
    }
    DeviceKind::Computer
}

pub fn is_private_lan_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(address) => {
            address.is_private() || address.is_link_local() || address.is_loopback()
        }
        IpAddr::V6(address) => address.is_loopback() || (address.segments()[0] & 0xfe00) == 0xfc00,
    }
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

    let header_device = DeviceKind::from_headers(&headers);
    ws.on_upgrade(move |socket| handle_socket(socket, state, header_device))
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
    let Some((origin_host, origin_port, scheme)) = parse_origin(origin) else {
        return false;
    };
    if scheme != state.runtime.transport.scheme() || !valid_port(origin_port, state) {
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
    host.parse::<IpAddr>().ok().map(|ip| ip.to_string())
}

fn valid_port(port: u16, state: &AppState) -> bool {
    match state.endpoint {
        EndpointKind::Local => port == state.runtime.local_port || port == state.runtime.dev_port,
        EndpointKind::Lan => port == state.runtime.lan_port,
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
        EndpointKind::Local => ip.is_loopback(),
        EndpointKind::Lan => ip.is_loopback() || is_private_lan_address(ip),
    }
}

async fn handle_socket(socket: WebSocket, state: AppState, header_device: DeviceKind) {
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
    let Some(role) = state.runtime.pairing.authorize(supplied_token) else {
        let _ = close_with(&mut sender, json!({ "type": "auth_failed" })).await;
        return;
    };
    if value.get("type").and_then(Value::as_str) != Some("auth") {
        let _ = close_with(&mut sender, json!({ "type": "auth_failed" })).await;
        return;
    }

    let can_manage_local = can_manage_local(role, state.endpoint);
    let client_device = value
        .get("deviceKind")
        .and_then(Value::as_str)
        .and_then(DeviceKind::from_client)
        .unwrap_or(header_device);
    let client_name = if can_manage_local {
        DeviceKind::Computer.display_name()
    } else {
        client_device.display_name()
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
        let Some(session) = state.runtime.sessions.get(id) else {
            let _ = close_with(
                &mut sender,
                json!({ "type": "session_missing", "message": "这个终端已结束，请刷新会话列表" }),
            )
            .await;
            return;
        };
        session
    } else {
        if !can_manage_local {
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
            .unwrap_or_else(|| state.runtime.home.clone());
        let Ok(cwd) = dunce::canonicalize(&cwd) else {
            let _ = close_with(
                &mut sender,
                json!({ "type": "error", "message": "项目目录不存在" }),
            )
            .await;
            return;
        };
        if !cwd.starts_with(&state.runtime.home) || !cwd.is_dir() {
            let _ = close_with(
                &mut sender,
                json!({ "type": "error", "message": "项目目录必须是 HOME 下的现有文件夹" }),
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

    let connection_id = state.runtime.sessions.next_connection_id();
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

    let lan_watch = (state.endpoint == EndpointKind::Lan).then(|| state.runtime.lan.subscribe());
    let mut last_client_activity = Instant::now();
    let mut control_heartbeat = tokio::time::interval(CONTROL_HEARTBEAT_CHECK);
    control_heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    control_heartbeat.tick().await;

    loop {
        tokio::select! {
            _ = control_heartbeat.tick() => {
                if control_lease_expired(last_client_activity, Instant::now())
                    && session.is_control_owner(connection_id)
                {
                    session.release_control(connection_id);
                }
            }
            _lan_disabled = async {
                if let Some(receiver) = lan_watch.as_ref() {
                    LanRuntime::wait_until_disabled(receiver.clone()).await;
                } else {
                    std::future::pending::<()>().await;
                }
            }, if lan_watch.is_some() => {
                let _ = close_with(
                    &mut sender,
                    json!({ "type": "lan_disabled", "message": "电脑已关闭局域网访问" }),
                ).await;
                break;
            }
            incoming = receiver.next() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    last_client_activity = Instant::now();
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
                        Some("heartbeat") => {}
                        Some("end") if can_manage_local => {
                            state.runtime.sessions.end(session.id());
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

fn can_manage_local(role: ClientRole, endpoint: EndpointKind) -> bool {
    role == ClientRole::Local && endpoint == EndpointKind::Local
}

fn control_lease_expired(last_activity: Instant, now: Instant) -> bool {
    now.saturating_duration_since(last_activity) >= CONTROL_IDLE_TIMEOUT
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };

    use crate::{
        pairing::PairingManager,
        session::{SessionManager, ShellSpec},
        state::{Runtime, Transport},
    };

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(1);

    fn state(endpoint: EndpointKind) -> AppState {
        state_with_transport(endpoint, Transport::Http)
    }

    fn state_with_transport(endpoint: EndpointKind, transport: Transport) -> AppState {
        let home = PathBuf::from("/tmp");
        let config = std::env::temp_dir().join(format!(
            "myserver-ws-test-{}-{}",
            std::process::id(),
            NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let runtime = Arc::new(Runtime::new(
            PairingManager::new("12345".into()),
            Arc::new(SessionManager::new(ShellSpec {
                program: "/bin/sh".into(),
                home: home.clone(),
            })),
            home,
            config,
            None,
            transport,
            3000,
            8888,
            PathBuf::from("frontend/dist"),
        ));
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
    fn local_capabilities_require_both_a_local_token_and_the_local_listener() {
        assert!(can_manage_local(ClientRole::Local, EndpointKind::Local));
        assert!(!can_manage_local(ClientRole::Local, EndpointKind::Lan));
        assert!(!can_manage_local(ClientRole::Remote, EndpointKind::Local));
        assert!(!can_manage_local(ClientRole::Remote, EndpointKind::Lan));
    }

    #[test]
    fn accepts_only_matching_same_host_http_origins_by_default() {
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
    fn https_origin_is_accepted_only_when_https_transport_is_enabled() {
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
    fn connected_clients_are_grouped_as_phone_tablet_or_computer() {
        assert_eq!(
            DeviceKind::from_client("phone").unwrap().display_name(),
            "手机"
        );
        assert_eq!(
            DeviceKind::from_client("tablet").unwrap().display_name(),
            "平板"
        );
        assert_eq!(
            DeviceKind::from_client("computer").unwrap().display_name(),
            "电脑"
        );
        assert_eq!(DeviceKind::from_client("watch"), None);
    }

    #[test]
    fn device_hints_fall_back_to_phone_tablet_or_computer() {
        let mut headers = HeaderMap::new();
        headers.insert(
            USER_AGENT,
            "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) Mobile/15E148"
                .parse()
                .unwrap(),
        );
        assert_eq!(DeviceKind::from_headers(&headers), DeviceKind::Phone);

        headers.insert(
            USER_AGENT,
            "Mozilla/5.0 (Linux; Android 14; SM-X700) AppleWebKit/537.36"
                .parse()
                .unwrap(),
        );
        headers.insert("sec-ch-ua-mobile", "?0".parse().unwrap());
        headers.insert("sec-ch-ua-platform", r#""Android""#.parse().unwrap());
        assert_eq!(DeviceKind::from_headers(&headers), DeviceKind::Tablet);

        headers.insert(
            USER_AGENT,
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36"
                .parse()
                .unwrap(),
        );
        headers.insert("sec-ch-ua-mobile", "?0".parse().unwrap());
        headers.insert("sec-ch-ua-platform", r#""Windows""#.parse().unwrap());
        assert_eq!(DeviceKind::from_headers(&headers), DeviceKind::Computer);
    }

    #[test]
    fn control_lease_times_out_after_45_seconds_without_client_activity() {
        let now = Instant::now();
        assert!(!control_lease_expired(now, now + Duration::from_secs(44)));
        assert!(control_lease_expired(now, now + Duration::from_secs(45)));
    }

    #[test]
    #[cfg(unix)]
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
    #[cfg(unix)]
    fn only_the_control_owner_can_write_or_resize_and_release_unlocks_the_session() {
        let state = state(EndpointKind::Local);
        let session = state.runtime.sessions.create(std::env::temp_dir()).unwrap();

        assert!(session.acquire_control(10, "本机工作台"));
        assert!(session.is_control_owner(10));
        assert!(!session.is_control_owner(11));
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
