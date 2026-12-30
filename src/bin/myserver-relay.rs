#[path = "../tunnel.rs"]
mod tunnel;

use std::{
    collections::HashMap,
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, anyhow};
use axum::{
    Json, Router,
    body::Body,
    extract::{
        State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket},
    },
    http::{
        HeaderMap, Method, Request, StatusCode, Uri,
        header::{HOST, ORIGIN},
    },
    response::{IntoResponse, Response},
    routing::{any, get},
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
use tower_http::services::ServeDir;
use url::Url;

use tunnel::{Frame, WireRequest, WireWsClose};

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
    #[arg(long, default_value_t = DEFAULT_MAX_BODY_BYTES)]
    max_body_bytes: usize,
}

#[derive(Clone)]
struct RelayApp {
    hub: Arc<TunnelHub>,
    public_origin: Option<Arc<PublicOrigin>>,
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

#[derive(Debug)]
struct PublicOrigin {
    scheme: String,
    host: String,
    port: u16,
}

impl PublicOrigin {
    fn parse(value: &str) -> Result<Self> {
        let url = Url::parse(value).with_context(|| format!("无效的 --public-origin：{value}"))?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
        {
            anyhow::bail!("--public-origin 只能是 http(s)://主机[:端口]");
        }
        let host = url
            .host_str()
            .ok_or_else(|| anyhow!("--public-origin 缺少主机名"))?
            .to_ascii_lowercase();
        let port = url
            .port_or_known_default()
            .ok_or_else(|| anyhow!("--public-origin 缺少端口"))?;
        Ok(Self {
            scheme: url.scheme().to_string(),
            host,
            port,
        })
    }

    fn authority_port(&self, authority: &str) -> Option<u16> {
        let url = Url::parse(&format!("{}://{authority}", self.scheme)).ok()?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !url
                .host_str()
                .is_some_and(|host| host.eq_ignore_ascii_case(&self.host))
        {
            return None;
        }
        let port = url.port_or_known_default()?;
        (port == self.port).then_some(port)
    }

    fn request_authority_port(&self, headers: &HeaderMap, uri: &Uri) -> Option<u16> {
        let header_port = single_header(headers, &HOST).map(|value| self.authority_port(value));
        if headers.contains_key(HOST) && header_port.is_none() {
            return None;
        }
        let uri_port = uri
            .authority()
            .map(|value| self.authority_port(value.as_str()));
        match (header_port, uri_port) {
            (Some(Some(port)), Some(Some(other))) if port == other => Some(port),
            (Some(Some(port)), None) | (None, Some(Some(port))) => Some(port),
            _ => None,
        }
    }

    fn origin_matches_port(&self, origin: &str, request_port: u16) -> bool {
        let Ok(url) = Url::parse(origin) else {
            return false;
        };
        url.scheme() == self.scheme
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
            && url
                .host_str()
                .is_some_and(|host| host.eq_ignore_ascii_case(&self.host))
            && url.port_or_known_default() == Some(request_port)
    }
}

fn single_header<'a>(headers: &'a HeaderMap, name: &axum::http::HeaderName) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn validate_request(
    state: &RelayApp,
    headers: &HeaderMap,
    uri: &Uri,
    method: &Method,
    require_origin: bool,
) -> Result<(), Response> {
    let Some(origin) = state.public_origin.as_ref() else {
        return Ok(());
    };
    let Some(port) = origin.request_authority_port(headers, uri) else {
        return Err(forbidden("请求主机不受允许"));
    };
    let request_origin = single_header(headers, &ORIGIN);
    if headers.contains_key(ORIGIN) && request_origin.is_none() {
        return Err(forbidden("请求来源不受允许"));
    }
    let origin_required =
        require_origin || (methods_mutate(method) && uri.path().starts_with("/api/"));
    if request_origin.is_some_and(|value| !origin.origin_matches_port(value, port))
        || (origin_required && request_origin.is_none())
    {
        return Err(forbidden("请求来源不受允许"));
    }
    Ok(())
}

fn methods_mutate(method: &Method) -> bool {
    !matches!(*method, Method::GET | Method::HEAD)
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
    Json(json!({ "mode": "public-workbench" }))
}

async fn tunnel_socket(State(state): State<RelayApp>, ws: WebSocketUpgrade) -> Response {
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
    if let Err(response) =
        validate_request(&state, &parts.headers, &parts.uri, &parts.method, false)
    {
        return response;
    }

    let uri = parts
        .uri
        .path_and_query()
        .map(|value| value.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());
    let wire_request = WireRequest {
        method: parts.method.to_string(),
        uri,
        headers: tunnel::wire_headers(&parts.headers, true),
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
    headers: HeaderMap,
    uri: Uri,
    ws: WebSocketUpgrade,
) -> Response {
    if let Err(response) = validate_request(&state, &headers, &uri, &Method::GET, true) {
        return response;
    }
    let path = uri
        .path_and_query()
        .map(|value| value.as_str().to_string())
        .unwrap_or_else(|| "/ws".to_string());
    let request = WireRequest {
        method: "GET".to_string(),
        uri: path,
        headers: tunnel::wire_headers(&headers, true),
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
    Router::new()
        .route(tunnel::TUNNEL_PATH, get(tunnel_socket))
        .route(tunnel::RELAY_INFO_PATH, get(relay_info))
        .route("/api", any(proxy_http))
        .route("/api/{*path}", any(proxy_http))
        .route("/ca.crt", get(proxy_http))
        .route("/ws", get(proxy_ws))
        .route("/ws/events", get(proxy_ws))
        .fallback_service(ServeDir::new(web_root).append_index_html_on_directories(true))
        .with_state(state)
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    if !args.web_root.is_dir() {
        anyhow::bail!("前端目录不存在：{}", args.web_root.display());
    }
    let public_origin = Some(Arc::new(PublicOrigin::parse(&args.public_origin)?));

    let state = RelayApp {
        hub: Arc::new(TunnelHub::new()),
        public_origin,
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
                result = server.serve(app.into_make_service()) => result.context("公网 HTTPS 服务异常退出"),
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
                result = server.serve(app.into_make_service()) => result.context("公网 HTTP 服务异常退出"),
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

    #[test]
    fn public_origin_accepts_exact_ip_port_and_https_origin() {
        let origin = PublicOrigin::parse("https://159.75.109.124:3397").unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(HOST, "159.75.109.124:3397".parse().unwrap());
        let uri: Uri = "/".parse().unwrap();
        assert_eq!(origin.request_authority_port(&headers, &uri), Some(3397));
        assert!(origin.origin_matches_port("https://159.75.109.124:3397", 3397));
        assert!(!origin.origin_matches_port("https://work.jiyiyi.cn", 3397));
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
    #[test]
    fn relay_rejects_wrong_host_and_origin_before_forwarding() {
        let state = RelayApp {
            hub: Arc::new(TunnelHub::new()),
            public_origin: Some(Arc::new(
                PublicOrigin::parse("https://159.75.109.124:3397").unwrap(),
            )),
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
        };
        let uri: Uri = "/api/test".parse().unwrap();

        let mut wrong_host = HeaderMap::new();
        wrong_host.insert(HOST, "work.jiyiyi.cn".parse().unwrap());
        let response =
            validate_request(&state, &wrong_host, &uri, &Method::GET, false).unwrap_err();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        let mut wrong_origin = HeaderMap::new();
        wrong_origin.insert(HOST, "159.75.109.124:3397".parse().unwrap());
        wrong_origin.insert(ORIGIN, "https://work.jiyiyi.cn".parse().unwrap());
        let response =
            validate_request(&state, &wrong_origin, &uri, &Method::POST, false).unwrap_err();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        let mut ok = HeaderMap::new();
        ok.insert(HOST, "159.75.109.124:3397".parse().unwrap());
        ok.insert(ORIGIN, "https://159.75.109.124:3397".parse().unwrap());
        assert!(validate_request(&state, &ok, &uri, &Method::POST, false).is_ok());
    }

    #[tokio::test]
    async fn relay_forwards_http_and_websocket_through_one_tunnel() {
        use futures_util::{SinkExt, StreamExt};
        use http_body_util::{BodyExt, Full};
        use hyper_util::{client::legacy::Client, rt::TokioExecutor};
        use tokio_tungstenite::tungstenite::Message;
        use tunnel::WireResponse;

        let state = RelayApp {
            hub: Arc::new(TunnelHub::new()),
            public_origin: None,
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
        };
        let app = relay_router_with_root(state, PathBuf::from("frontend/dist"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let (mut tunnel, _) =
            tokio_tungstenite::connect_async(format!("ws://{addr}{}", tunnel::TUNNEL_PATH))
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
            assert_eq!(request.uri, "/api/test");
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
                    .uri(format!("http://{addr}/api/test"))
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

        let (mut browser, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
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
