#[path = "../tunnel.rs"]
mod tunnel;

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result};
use axum::{
    Json, Router,
    body::Body,
    extract::{
        ConnectInfo, State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket, rejection::WebSocketUpgradeRejection},
    },
    http::{
        HeaderMap, HeaderValue, Method, Request, StatusCode, Uri,
        header::{HOST, ORIGIN, WWW_AUTHENTICATE},
    },
    middleware::{self, Next},
    response::{IntoResponse, Redirect, Response},
    routing::{MethodFilter, any, get, get_service, on},
};
use axum_server::{Handle, tls_rustls::RustlsConfig};
use bytes::Bytes;
use clap::Parser;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::{
    sync::{mpsc, watch},
    time::timeout,
};
use tower_http::services::{ServeDir, ServeFile};

use tunnel::{Frame, PublicOrigin, WireRequest, WireWsClose, X_REAL_IP};

const DEFAULT_MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(15);
const WEBSOCKET_OPEN_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Parser, Debug)]
#[command(about = "myserver 公网页面与转发服务器")]
struct Args {
    #[arg(long, default_value = "0.0.0.0:3397")]
    listen: SocketAddr,
    #[arg(long, default_value = "frontend/dist")]
    web_root: PathBuf,
    #[arg(long, help = "HTTPS 证书 PEM 路径；与 --key 同时提供时启用 TLS")]
    cert: Option<PathBuf>,
    #[arg(long, help = "HTTPS 私钥 PEM 路径；与 --cert 同时提供时启用 TLS")]
    key: Option<PathBuf>,
    #[arg(
        long,
        help = "浏览器访问的规范公网 origin，例如 https://159.75.109.124:3397"
    )]
    public_origin: String,
    #[arg(
        long,
        help = "受信任的反向代理 TCP 对端 IP；代理必须覆盖 X-Real-IP，不可透传客户端值"
    )]
    trusted_proxy_ip: Option<IpAddr>,
    #[arg(long, default_value_t = DEFAULT_MAX_BODY_BYTES)]
    max_body_bytes: usize,
}

#[derive(Clone)]
struct RelayApp {
    hub: Arc<TunnelHub>,
    public_origin: Arc<PublicOrigin>,
    relay_auth: HeaderValue,
    trusted_proxy_ip: Option<IpAddr>,
    max_body_bytes: usize,
}

struct TunnelHub {
    active: RwLock<Option<Arc<ActiveTunnel>>>,
    next_tunnel: AtomicU64,
    next_stream: AtomicU64,
}

struct ActiveTunnel {
    id: u64,
    outbound: mpsc::UnboundedSender<Frame>,
    streams: Mutex<HashMap<u64, mpsc::UnboundedSender<Frame>>>,
    shutdown: watch::Sender<bool>,
}

impl TunnelHub {
    fn new() -> Self {
        Self {
            active: RwLock::new(None),
            next_tunnel: AtomicU64::new(1),
            next_stream: AtomicU64::new(1),
        }
    }

    fn install(&self, tunnel: Arc<ActiveTunnel>) {
        let previous = self
            .active
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .replace(tunnel);
        if let Some(previous) = previous {
            previous.shutdown.send_replace(true);
        }
    }

    fn remove_if_current(&self, id: u64) {
        let mut active = self
            .active
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if active.as_ref().is_some_and(|tunnel| tunnel.id == id) {
            active.take();
        }
    }

    fn open_stream(&self) -> Option<(u64, mpsc::UnboundedReceiver<Frame>, Arc<ActiveTunnel>)> {
        let active = self
            .active
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()?;
        let stream_id = self.next_stream.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::unbounded_channel();
        active
            .streams
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(stream_id, sender);
        Some((stream_id, receiver, active))
    }
}

impl ActiveTunnel {
    fn send(&self, frame: Frame) -> bool {
        self.outbound.send(frame).is_ok()
    }

    fn dispatch(&self, frame: Frame) {
        let stream_id = frame.stream_id();
        let sender = self
            .streams
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&stream_id)
            .cloned();
        if let Some(sender) = sender {
            let _ = sender.send(frame);
        }
    }

    fn remove_stream(&self, stream_id: u64) {
        self.streams
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&stream_id);
    }

    fn clear_streams(&self) {
        self.streams
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }
}

struct StreamGuard {
    active: Arc<ActiveTunnel>,
    stream_id: u64,
    finished: bool,
}

impl StreamGuard {
    fn new(active: Arc<ActiveTunnel>, stream_id: u64) -> Self {
        Self {
            active,
            stream_id,
            finished: false,
        }
    }

    fn finish(&mut self) {
        if !self.finished {
            self.active.remove_stream(self.stream_id);
            self.finished = true;
        }
    }
}

impl Drop for StreamGuard {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.active.send(Frame::Cancel {
                stream_id: self.stream_id,
            });
            self.active.remove_stream(self.stream_id);
        }
    }
}

async fn require_public_headers(
    State(state): State<RelayApp>,
    request: Request<Body>,
    next: Next,
) -> Response {
    if let Err(error) =
        state
            .public_origin
            .validate_headers(request.headers(), request.uri(), false)
    {
        return forbidden(error);
    }
    next.run(request).await
}

fn verified_client_ip(peer: IpAddr, trusted_proxy: Option<IpAddr>, headers: &HeaderMap) -> IpAddr {
    let peer = peer.to_canonical();
    if trusted_proxy == Some(peer) {
        return tunnel::asserted_client_ip(headers).unwrap_or(peer);
    }
    peer
}

fn forwarded_headers(
    state: &RelayApp,
    mut headers: HeaderMap,
    uri: &Uri,
    peer: SocketAddr,
    require_origin: bool,
) -> Result<Vec<(String, String)>, Response> {
    let host = state
        .public_origin
        .validate_headers(&headers, uri, require_origin)
        .map_err(forbidden)?;
    // Hyper leaves HTTP/2 :authority on the URI. Materialize it as Host for the HTTP/1 hop.
    let host = HeaderValue::from_str(host).map_err(|_| forbidden("请求主机不受允许"))?;
    let origin = headers.get(ORIGIN).cloned();
    let client_ip = verified_client_ip(peer.ip(), state.trusted_proxy_ip, &headers);
    tunnel::remove_hop_by_hop(&mut headers);
    tunnel::strip_forwarding_headers(&mut headers);
    headers.insert(HOST, host);
    if let Some(origin) = origin {
        headers.insert(ORIGIN, origin);
    }
    headers.insert(
        X_REAL_IP,
        HeaderValue::from_str(&client_ip.to_string()).expect("valid IP header"),
    );
    Ok(tunnel::wire_headers(&headers, true))
}

fn forbidden(message: &str) -> Response {
    (StatusCode::FORBIDDEN, Json(json!({ "error": message }))).into_response()
}

fn unavailable() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({ "error": "本机服务尚未连接到公网转发服务器" })),
    )
        .into_response()
}

async fn relay_info() -> Json<serde_json::Value> {
    Json(json!({ "mode": "public-remote" }))
}

async fn tunnel_socket(
    State(state): State<RelayApp>,
    headers: HeaderMap,
    uri: Uri,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    if !tunnel::relay_auth_matches(&headers, &state.relay_auth) {
        return (
            StatusCode::UNAUTHORIZED,
            [(WWW_AUTHENTICATE, "Bearer")],
            Json(json!({ "error": "公网隧道凭据无效" })),
        )
            .into_response();
    }
    if let Err(error) = state.public_origin.validate_headers(&headers, &uri, false) {
        return forbidden(error);
    }
    let ws = match upgrade {
        Ok(ws) => ws,
        Err(error) => return error.into_response(),
    };
    ws.on_upgrade(move |socket| handle_tunnel(socket, state))
}

async fn handle_tunnel(socket: WebSocket, state: RelayApp) {
    let tunnel_id = state.hub.next_tunnel.fetch_add(1, Ordering::Relaxed);
    let (outbound, mut outgoing) = mpsc::unbounded_channel();
    let (shutdown, mut shutdown_rx) = watch::channel(false);
    let active = Arc::new(ActiveTunnel {
        id: tunnel_id,
        outbound,
        streams: Mutex::new(HashMap::new()),
        shutdown,
    });
    state.hub.install(active.clone());
    eprintln!("本机转发连接已建立（连接 {tunnel_id}）");

    let (mut sink, mut incoming) = socket.split();
    loop {
        tokio::select! {
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    break;
                }
            }
            frame = outgoing.recv() => {
                let Some(frame) = frame else { break };
                if sink.send(Message::Binary(frame.encode().into())).await.is_err() {
                    break;
                }
            }
            message = incoming.next() => {
                match message {
                    Some(Ok(Message::Binary(bytes))) => {
                        match Frame::decode(&bytes) {
                            Ok(frame) => active.dispatch(frame),
                            Err(error) => eprintln!("忽略无效 tunnel 帧：{error}"),
                        }
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Text(_))) => {
                        eprintln!("忽略非二进制的 tunnel 文本帧");
                    }
                    Some(Err(error)) => {
                        eprintln!("本机转发连接读取失败：{error}");
                        break;
                    }
                }
            }
        }
    }

    active.clear_streams();
    state.hub.remove_if_current(tunnel_id);
    let _ = sink.close().await;
    eprintln!("本机转发连接已断开（连接 {tunnel_id}）");
}

async fn proxy_http(State(state): State<RelayApp>, request: Request<Body>) -> Response {
    let (parts, body) = request.into_parts();
    if !tunnel::public_api_route_allowed(parts.uri.path(), &parts.method) {
        return forbidden("公网入口不允许此操作");
    }
    let Some(ConnectInfo(peer)) = parts.extensions.get::<ConnectInfo<SocketAddr>>() else {
        return forbidden("无法验证客户端连接");
    };
    let headers = match forwarded_headers(
        &state,
        parts.headers,
        &parts.uri,
        *peer,
        parts.method == Method::POST,
    ) {
        Ok(headers) => headers,
        Err(response) => return response,
    };
    let uri = parts
        .uri
        .path_and_query()
        .expect("allowlisted path")
        .to_string();
    let wire_request = WireRequest {
        method: parts.method.to_string(),
        uri,
        headers,
    };
    let body = match axum::body::to_bytes(body, state.max_body_bytes).await {
        Ok(body) => body,
        Err(_) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(json!({ "error": "请求体超过公网转发限制" })),
            )
                .into_response();
        }
    };

    let Some((stream_id, mut receiver, active)) = state.hub.open_stream() else {
        return unavailable();
    };
    let mut guard = StreamGuard::new(Arc::clone(&active), stream_id);
    if !active.send(Frame::RequestHead {
        stream_id,
        request: wire_request,
    }) {
        return unavailable();
    }
    for chunk in body.chunks(tunnel::DATA_FRAME_CHUNK_BYTES) {
        if !active.send(Frame::RequestData {
            stream_id,
            data: Bytes::copy_from_slice(chunk),
        }) {
            return unavailable();
        }
    }
    if !active.send(Frame::RequestEnd { stream_id }) {
        return unavailable();
    }

    let first = match timeout(CONTROL_TIMEOUT, receiver.recv()).await {
        Ok(frame) => frame,
        Err(_) => return gateway_timeout("等待本机响应超时"),
    };
    match first {
        Some(Frame::ResponseHead { response, .. }) => {
            let Ok(status) = StatusCode::from_u16(response.status) else {
                return bad_gateway("本机返回了无效状态码");
            };
            let mut builder = Response::builder().status(status);
            {
                let headers = builder.headers_mut().expect("response builder headers");
                *headers = tunnel::headers_from_wire(&response.headers);
            }
            if parts.method == Method::HEAD || status == StatusCode::NO_CONTENT {
                guard.finish();
                return builder
                    .body(Body::empty())
                    .unwrap_or_else(|_| bad_gateway("无法构造本机响应"));
            }
            let body = Body::from_stream(response_stream(receiver, guard));
            builder
                .body(body)
                .unwrap_or_else(|_| bad_gateway("无法构造本机响应"))
        }
        Some(Frame::Error { message, .. }) => bad_gateway(&message),
        Some(Frame::Cancel { .. }) | None => unavailable(),
        Some(other) => bad_gateway(&format!("本机返回了意外帧：{other:?}")),
    }
}

fn response_stream(
    receiver: mpsc::UnboundedReceiver<Frame>,
    guard: StreamGuard,
) -> impl futures_util::Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static {
    futures_util::stream::unfold((receiver, guard), |(mut receiver, mut guard)| async move {
        loop {
            match receiver.recv().await {
                Some(Frame::ResponseData { data, .. }) => {
                    return Some((Ok(data), (receiver, guard)));
                }
                Some(Frame::ResponseEnd { .. }) | None => {
                    guard.finish();
                    return None;
                }
                Some(Frame::Error { message, .. }) => {
                    guard.finish();
                    return Some((Err(std::io::Error::other(message)), (receiver, guard)));
                }
                Some(_) => continue,
            }
        }
    })
}

async fn proxy_ws(
    State(state): State<RelayApp>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    ws: WebSocketUpgrade,
) -> Response {
    if !tunnel::public_ws_route_allowed(uri.path(), &method) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let headers = match forwarded_headers(&state, headers, &uri, peer, true) {
        Ok(headers) => headers,
        Err(response) => return response,
    };
    let request = WireRequest {
        method: method.to_string(),
        uri: uri.path_and_query().expect("allowlisted path").to_string(),
        headers,
    };
    let Some((stream_id, mut receiver, active)) = state.hub.open_stream() else {
        return unavailable();
    };
    let mut guard = StreamGuard::new(Arc::clone(&active), stream_id);
    if !active.send(Frame::WsOpen { stream_id, request }) {
        return unavailable();
    }

    let first = match timeout(WEBSOCKET_OPEN_TIMEOUT, receiver.recv()).await {
        Ok(frame) => frame,
        Err(_) => return gateway_timeout("等待本机 WebSocket 握手超时"),
    };
    match first {
        Some(Frame::WsOpened { .. }) => ws.on_upgrade(move |socket| {
            bridge_browser_websocket(socket, stream_id, receiver, active, guard)
        }),
        Some(Frame::WsRejected { response, .. }) => {
            guard.finish();
            let Ok(status) = StatusCode::from_u16(response.status) else {
                return bad_gateway("本机返回了无效 WebSocket 握手状态");
            };
            let headers = tunnel::headers_from_wire(&response.headers);
            let mut builder = Response::builder().status(status);
            *builder.headers_mut().expect("response builder headers") = headers;
            builder
                .body(Body::from(response.body))
                .unwrap_or_else(|_| bad_gateway("无法构造 WebSocket 拒绝响应"))
        }
        Some(Frame::Error { message, .. }) => bad_gateway(&message),
        Some(Frame::Cancel { .. }) | None => unavailable(),
        Some(other) => bad_gateway(&format!("本机返回了意外 WebSocket 帧：{other:?}")),
    }
}

async fn bridge_browser_websocket(
    socket: WebSocket,
    stream_id: u64,
    mut receiver: mpsc::UnboundedReceiver<Frame>,
    active: Arc<ActiveTunnel>,
    mut guard: StreamGuard,
) {
    let (mut sink, mut incoming) = socket.split();
    loop {
        tokio::select! {
            message = incoming.next() => {
                match message {
                    Some(Ok(Message::Text(text))) => {
                        if !active.send(Frame::WsText { stream_id, text: text.to_string() }) { break; }
                    }
                    Some(Ok(Message::Binary(data))) => {
                        if !active.send(Frame::WsBinary { stream_id, data }) { break; }
                    }
                    Some(Ok(Message::Ping(data))) => {
                        if !active.send(Frame::WsPing { stream_id, data }) { break; }
                    }
                    Some(Ok(Message::Pong(data))) => {
                        if !active.send(Frame::WsPong { stream_id, data }) { break; }
                    }
                    Some(Ok(Message::Close(close))) => {
                        let close = close.map(|frame| WireWsClose {
                            code: frame.code,
                            reason: frame.reason.to_string(),
                        });
                        let _ = active.send(Frame::WsClose {
                            stream_id,
                            close: close.unwrap_or(WireWsClose { code: 1000, reason: String::new() }),
                        });
                        break;
                    }
                    Some(Err(_)) | None => break,
                }
            }
            frame = receiver.recv() => {
                match frame {
                    Some(Frame::WsText { text, .. }) => {
                        if sink.send(Message::Text(text.into())).await.is_err() { break; }
                    }
                    Some(Frame::WsBinary { data, .. }) => {
                        if sink.send(Message::Binary(data)).await.is_err() { break; }
                    }
                    Some(Frame::WsPing { data, .. }) => {
                        if sink.send(Message::Ping(data)).await.is_err() { break; }
                    }
                    Some(Frame::WsPong { data, .. }) => {
                        if sink.send(Message::Pong(data)).await.is_err() { break; }
                    }
                    Some(Frame::WsClose { close, .. }) => {
                        let _ = sink.send(Message::Close(Some(CloseFrame {
                            code: close.code,
                            reason: close.reason.into(),
                        }))).await;
                        break;
                    }
                    Some(Frame::Cancel { .. }) | None => break,
                    Some(_) => {}
                }
            }
        }
    }
    let _ = sink.close().await;
    guard.finish();
    let _ = active;
}

fn bad_gateway(message: &str) -> Response {
    (StatusCode::BAD_GATEWAY, Json(json!({ "error": message }))).into_response()
}

fn gateway_timeout(message: &str) -> Response {
    (
        StatusCode::GATEWAY_TIMEOUT,
        Json(json!({ "error": message })),
    )
        .into_response()
}

fn relay_router_with_root(state: RelayApp, web_root: PathBuf) -> Router {
    let pages = Router::new()
        .route("/", get(|| async { Redirect::temporary("/remote") }))
        .route(
            "/index.html",
            get(|| async { Redirect::temporary("/remote") }),
        )
        .route(
            "/remote",
            get_service(ServeFile::new(web_root.join("index.html"))),
        )
        .route(
            "/favicon.svg",
            get_service(ServeFile::new(web_root.join("favicon.svg"))),
        )
        .nest_service(
            "/assets",
            ServeDir::new(web_root.join("assets")).append_index_html_on_directories(false),
        )
        .nest_service(
            "/fonts",
            ServeDir::new(web_root.join("fonts")).append_index_html_on_directories(false),
        )
        .route(tunnel::RELAY_INFO_PATH, get(relay_info))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            require_public_headers,
        ));
    Router::new()
        .merge(pages)
        .route(tunnel::TUNNEL_PATH, on(MethodFilter::GET, tunnel_socket))
        .route("/api", any(proxy_http))
        .route("/api/{*path}", any(proxy_http))
        .route("/ws", on(MethodFilter::GET, proxy_ws))
        .route("/ws/events", on(MethodFilter::GET, proxy_ws))
        .with_state(state)
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    if !args.web_root.is_dir() {
        anyhow::bail!("前端目录不存在：{}", args.web_root.display());
    }
    let public_origin = Arc::new(PublicOrigin::parse(&args.public_origin)?);
    let relay_token = std::env::var(tunnel::RELAY_TOKEN_ENV)
        .with_context(|| format!("必须设置 {}", tunnel::RELAY_TOKEN_ENV))?;
    let relay_auth = tunnel::relay_auth_header(&relay_token)?;

    let state = RelayApp {
        hub: Arc::new(TunnelHub::new()),
        public_origin,
        relay_auth,
        trusted_proxy_ip: args.trusted_proxy_ip.map(|ip| ip.to_canonical()),
        max_body_bytes: args.max_body_bytes.max(1),
    };
    let app = relay_router_with_root(state, args.web_root.clone());

    let listener = std::net::TcpListener::bind(args.listen)
        .with_context(|| format!("无法监听公网地址 {}", args.listen))?;
    listener.set_nonblocking(true)?;
    let handle = Handle::new();

    match (args.cert.as_ref(), args.key.as_ref()) {
        (Some(cert), Some(key)) => {
            let tls = RustlsConfig::from_pem_file(cert, key)
                .await
                .context("无法加载公网 HTTPS 证书")?;
            let server = axum_server::from_tcp_rustls(listener, tls)
                .context("无法创建公网 HTTPS 服务")?
                .handle(handle.clone());
            eprintln!(
                "myserver-relay HTTPS 已监听 {}，前端目录 {}",
                args.listen,
                args.web_root.display()
            );
            tokio::select! {
                result = server.serve(app.into_make_service_with_connect_info::<SocketAddr>()) => result.context("公网 HTTPS 服务异常退出"),
                _ = tokio::signal::ctrl_c() => {
                    handle.graceful_shutdown(Some(Duration::from_secs(2)));
                    Ok(())
                }
            }
        }
        (None, None) => {
            let server = axum_server::from_tcp(listener)
                .context("无法创建公网 HTTP 服务")?
                .handle(handle.clone());
            eprintln!(
                "myserver-relay HTTP 已监听 {}，前端目录 {}",
                args.listen,
                args.web_root.display()
            );
            tokio::select! {
                result = server.serve(app.into_make_service_with_connect_info::<SocketAddr>()) => result.context("公网 HTTP 服务异常退出"),
                _ = tokio::signal::ctrl_c() => {
                    handle.graceful_shutdown(Some(Duration::from_secs(2)));
                    Ok(())
                }
            }
        }
        _ => anyhow::bail!("--cert 和 --key 必须同时提供"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use axum::http::header::AUTHORIZATION;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    const TEST_TOKEN: &str = "abcdefghijklmnopqrstuvwxyz123456";
    const TEST_HOST: &str = "remote.example:3397";

    fn test_state(origin: &str) -> RelayApp {
        RelayApp {
            hub: Arc::new(TunnelHub::new()),
            public_origin: Arc::new(PublicOrigin::parse(origin).unwrap()),
            relay_auth: tunnel::relay_auth_header(TEST_TOKEN).unwrap(),
            trusted_proxy_ip: None,
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
        }
    }

    async fn start_relay() -> (SocketAddr, RelayApp, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = test_state(&format!("http://{addr}"));
        let app = relay_router_with_root(state.clone(), PathBuf::from("frontend/dist"));
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        (addr, state, server)
    }

    fn tunnel_request(addr: SocketAddr, path: &str, token: Option<&str>) -> Request<()> {
        let mut request = format!("ws://{addr}{path}").into_client_request().unwrap();
        if let Some(token) = token {
            request
                .headers_mut()
                .insert(AUTHORIZATION, tunnel::relay_auth_header(token).unwrap());
        }
        request
    }

    #[test]
    fn public_origin_validates_http2_authority_and_origin() {
        let state = test_state("https://remote.example:3397");
        let mut headers = HeaderMap::new();
        headers.insert(ORIGIN, "https://remote.example:3397".parse().unwrap());
        let uri: Uri = "http://remote.example:3397/api/pair".parse().unwrap();
        let peer = "192.0.2.4:5555".parse().unwrap();
        let validated = forwarded_headers(&state, headers.clone(), &uri, peer, true).unwrap();
        assert!(validated.contains(&("host".into(), TEST_HOST.into())));

        headers.insert(HOST, "remote.example:443".parse().unwrap());
        assert!(forwarded_headers(&state, headers.clone(), &uri, peer, true).is_err());
        headers.remove(HOST);
        headers.insert(ORIGIN, "https://other.example:3397".parse().unwrap());
        assert!(forwarded_headers(&state, headers.clone(), &uri, peer, true).is_err());
        headers.remove(ORIGIN);
        assert!(forwarded_headers(&state, headers, &uri, peer, true).is_err());
    }

    #[test]
    fn only_an_explicitly_trusted_tcp_peer_can_assert_a_single_client_ip() {
        let peer: IpAddr = "127.0.0.1".parse().unwrap();
        let trusted: IpAddr = "192.0.2.4".parse().unwrap();
        let asserted: IpAddr = "198.51.100.6".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(X_REAL_IP, "198.51.100.6".parse().unwrap());
        assert_eq!(verified_client_ip(peer, None, &headers), peer);
        assert_eq!(verified_client_ip(peer, Some(trusted), &headers), peer);
        assert_eq!(
            verified_client_ip(trusted, Some(trusted), &headers),
            asserted
        );
        headers.append(X_REAL_IP, "198.51.100.7".parse().unwrap());
        assert_eq!(
            verified_client_ip(trusted, Some(trusted), &headers),
            trusted
        );
        headers.insert(X_REAL_IP, "198.51.100.6, 198.51.100.7".parse().unwrap());
        assert_eq!(
            verified_client_ip(trusted, Some(trusted), &headers),
            trusted
        );
    }

    #[test]
    fn tunnel_hub_replaces_previous_connection() {
        let hub = TunnelHub::new();
        let (first_tx, _first_rx) = mpsc::unbounded_channel();
        let (first_shutdown, first_watch) = watch::channel(false);
        let first = Arc::new(ActiveTunnel {
            id: 1,
            outbound: first_tx,
            streams: Mutex::new(HashMap::new()),
            shutdown: first_shutdown,
        });
        hub.install(first);
        let (second_tx, _second_rx) = mpsc::unbounded_channel();
        let (second_shutdown, _second_watch) = watch::channel(false);
        hub.install(Arc::new(ActiveTunnel {
            id: 2,
            outbound: second_tx,
            streams: Mutex::new(HashMap::new()),
            shutdown: second_shutdown,
        }));
        assert!(*first_watch.borrow());
        let (_, _, active) = hub.open_stream().unwrap();
        assert_eq!(active.id, 2);
    }

    #[tokio::test]
    async fn tunnel_authentication_precedes_installing_or_replacing_a_connection() {
        use tokio_tungstenite::tungstenite::Error;

        let (addr, state, server) = start_relay().await;
        for token in [None, Some("xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx")] {
            let request = tunnel_request(addr, tunnel::TUNNEL_PATH, token);
            assert!(matches!(
                tokio_tungstenite::connect_async(request).await,
                Err(Error::Http(response)) if response.status() == StatusCode::UNAUTHORIZED
            ));
            assert!(state.hub.active.read().unwrap().is_none());
        }
        let request = tunnel_request(addr, tunnel::TUNNEL_PATH, Some(TEST_TOKEN));
        let (_authenticated, _) = tokio_tungstenite::connect_async(request).await.unwrap();
        let active_id = timeout(Duration::from_secs(1), async {
            loop {
                if let Some(active) = state.hub.active.read().unwrap().as_ref() {
                    break active.id;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let mut bad = tunnel_request(addr, tunnel::TUNNEL_PATH, Some(TEST_TOKEN));
        bad.headers_mut()
            .append(AUTHORIZATION, "Bearer duplicate".parse().unwrap());
        assert!(matches!(
            tokio_tungstenite::connect_async(bad).await,
            Err(Error::Http(response)) if response.status() == StatusCode::UNAUTHORIZED
        ));
        let legacy = tunnel_request(addr, "/__myserver/tunnel", Some(TEST_TOKEN));
        assert!(matches!(
            tokio_tungstenite::connect_async(legacy).await,
            Err(Error::Http(response)) if response.status() == StatusCode::NOT_FOUND
        ));
        let active = state.hub.active.read().unwrap().clone().unwrap();
        assert_eq!(active.id, active_id);
        assert!(!*active.shutdown.borrow());
        server.abort();
    }

    #[tokio::test]
    async fn offline_relay_serves_remote_page_and_only_its_allowlisted_static_files() {
        use axum::http::header::LOCATION;
        use tower::ServiceExt;

        struct TempRoot(PathBuf);
        impl Drop for TempRoot {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let nonce = getrandom::u64().unwrap();
        let root = TempRoot(std::env::temp_dir().join(format!("myserver-relay-static-{nonce}")));
        std::fs::create_dir(&root.0).unwrap();
        std::fs::create_dir(root.0.join("assets")).unwrap();
        for (path, bytes) in [
            ("index.html", "remote entry"),
            ("assets/test.js", "asset"),
            ("not-public.txt", "private"),
        ] {
            std::fs::write(root.0.join(path), bytes).unwrap();
        }
        let app = relay_router_with_root(test_state("https://remote.example:3397"), root.0.clone());
        let request = |path: &str| {
            Request::builder()
                .uri(path)
                .header(HOST, TEST_HOST)
                .extension(ConnectInfo("127.0.0.1:1000".parse::<SocketAddr>().unwrap()))
                .body(Body::empty())
                .unwrap()
        };
        for path in ["/", "/index.html"] {
            let response = app.clone().oneshot(request(path)).await.unwrap();
            assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
            assert_eq!(response.headers()[LOCATION], "/remote");
        }
        for (path, contents) in [
            ("/remote", "remote entry"),
            ("/assets/test.js", "asset"),
            (tunnel::RELAY_INFO_PATH, r#"{"mode":"public-remote"}"#),
        ] {
            let response = app.clone().oneshot(request(path)).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            let body = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap();
            assert_eq!(&body[..], contents.as_bytes());
        }
        let api = app
            .clone()
            .oneshot(request("/api/pair/info"))
            .await
            .unwrap();
        assert_eq!(api.status(), StatusCode::SERVICE_UNAVAILABLE);
        for path in [
            "/not-public.txt",
            "/assets/../not-public.txt",
            "/ca.crt",
            "/local",
            "/ws/other",
        ] {
            let response = app.clone().oneshot(request(path)).await.unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        }
    }

    #[tokio::test]
    async fn disallowed_requests_never_forward_even_with_an_active_tunnel() {
        use tower::ServiceExt;

        let state = test_state("https://remote.example:3397");
        let (outbound, mut receiver) = mpsc::unbounded_channel();
        let (shutdown, _) = watch::channel(false);
        state.hub.install(Arc::new(ActiveTunnel {
            id: 1,
            outbound,
            streams: Mutex::new(HashMap::new()),
            shutdown,
        }));
        let app = relay_router_with_root(state, PathBuf::from("frontend/dist"));
        for (method, path) in [
            ("POST", "/api/local/session"),
            ("GET", "/api/local/projects"),
            ("POST", "/api/remote/settings"),
            ("GET", "/api/remote/settings"),
            ("GET", "/api/remote/sessions/1"),
            ("POST", "/api/git"),
            ("HEAD", "/api/remote/sessions"),
            ("GET", "/api/pair"),
            ("POST", "/api/pair/info"),
            ("GET", "/api/git/diff/"),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(path)
                        .header(HOST, TEST_HOST)
                        .header(ORIGIN, "https://remote.example:3397")
                        .extension(ConnectInfo("127.0.0.1:1000".parse::<SocketAddr>().unwrap()))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method} {path}");
        }
        assert!(matches!(
            receiver.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
    }

    #[tokio::test]
    async fn relay_forwards_http_and_websocket_through_one_tunnel() {
        use futures_util::{SinkExt, StreamExt};
        use http_body_util::{BodyExt, Full};
        use hyper_util::{client::legacy::Client, rt::TokioExecutor};
        use tokio_tungstenite::tungstenite::Message;
        use tunnel::WireResponse;

        let (addr, _, server) = start_relay().await;
        let (mut tunnel, _) = tokio_tungstenite::connect_async(tunnel_request(
            addr,
            tunnel::TUNNEL_PATH,
            Some(TEST_TOKEN),
        ))
        .await
        .unwrap();

        let tunnel_task = tokio::spawn(async move {
            let Some(Ok(Message::Binary(bytes))) = tunnel.next().await else {
                panic!("expected request head frame");
            };
            let Frame::RequestHead { stream_id, request } = Frame::decode(&bytes).unwrap() else {
                panic!("expected request head");
            };
            assert_eq!(request.method, "GET");
            assert_eq!(request.uri, "/api/pair/info");
            let headers = tunnel::headers_from_wire(&request.headers);
            assert_eq!(headers[HOST], addr.to_string());
            assert_eq!(headers[X_REAL_IP], "127.0.0.1");
            assert!(!headers.contains_key("x-forwarded-for"));
            assert!(!headers.contains_key("forwarded"));
            let Some(Ok(Message::Binary(bytes))) = tunnel.next().await else {
                panic!("expected request end frame");
            };
            assert!(
                matches!(Frame::decode(&bytes).unwrap(), Frame::RequestEnd { stream_id: id } if id == stream_id)
            );
            tunnel
                .send(Message::Binary(
                    Frame::ResponseHead {
                        stream_id,
                        response: WireResponse {
                            status: 200,
                            headers: vec![("content-type".into(), "text/plain".into())],
                        },
                    }
                    .encode()
                    .into(),
                ))
                .await
                .unwrap();
            tunnel
                .send(Message::Binary(
                    Frame::ResponseData {
                        stream_id,
                        data: Bytes::from_static(b"relay-http-ok"),
                    }
                    .encode()
                    .into(),
                ))
                .await
                .unwrap();
            tunnel
                .send(Message::Binary(
                    Frame::ResponseEnd { stream_id }.encode().into(),
                ))
                .await
                .unwrap();
            tunnel
        });

        let client = Client::builder(TokioExecutor::new()).build_http::<Full<Bytes>>();
        let response = client
            .request(
                Request::builder()
                    .uri(format!("http://{addr}/api/pair/info"))
                    .header(X_REAL_IP, "198.51.100.44")
                    .header("x-forwarded-for", "198.51.100.45")
                    .header("forwarded", "for=198.51.100.46")
                    .body(Full::new(Bytes::new()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body[..], b"relay-http-ok");
        let mut tunnel = tunnel_task.await.unwrap();

        let tunnel_task = tokio::spawn(async move {
            let Some(Ok(Message::Binary(bytes))) = tunnel.next().await else {
                panic!("expected websocket open frame");
            };
            let Frame::WsOpen { stream_id, request } = Frame::decode(&bytes).unwrap() else {
                panic!("expected websocket open");
            };
            assert_eq!(request.uri, "/ws");
            let headers = tunnel::headers_from_wire(&request.headers);
            assert_eq!(headers[HOST], addr.to_string());
            assert_eq!(headers[ORIGIN], format!("http://{addr}"));
            assert_eq!(headers[X_REAL_IP], "127.0.0.1");
            tunnel
                .send(Message::Binary(
                    Frame::WsOpened { stream_id }.encode().into(),
                ))
                .await
                .unwrap();
            let Some(Ok(Message::Binary(bytes))) = tunnel.next().await else {
                panic!("expected websocket text frame");
            };
            let Frame::WsText {
                stream_id: id,
                text,
            } = Frame::decode(&bytes).unwrap()
            else {
                panic!("expected websocket text");
            };
            assert_eq!(id, stream_id);
            assert_eq!(text, "ping");
            tunnel
                .send(Message::Binary(
                    Frame::WsText {
                        stream_id,
                        text: "pong".into(),
                    }
                    .encode()
                    .into(),
                ))
                .await
                .unwrap();
            tunnel
                .send(Message::Binary(
                    Frame::WsClose {
                        stream_id,
                        close: WireWsClose {
                            code: 1000,
                            reason: "done".into(),
                        },
                    }
                    .encode()
                    .into(),
                ))
                .await
                .unwrap();
        });

        let mut browser_request = format!("ws://{addr}/ws").into_client_request().unwrap();
        browser_request
            .headers_mut()
            .insert(ORIGIN, format!("http://{addr}").parse().unwrap());
        browser_request
            .headers_mut()
            .insert(X_REAL_IP, "198.51.100.47".parse().unwrap());
        let (mut browser, _) = tokio_tungstenite::connect_async(browser_request)
            .await
            .unwrap();
        browser.send(Message::Text("ping".into())).await.unwrap();
        let message = timeout(WEBSOCKET_OPEN_TIMEOUT, browser.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(message, Message::Text("pong".into()));
        tunnel_task.await.unwrap();
        server.abort();
    }
}
