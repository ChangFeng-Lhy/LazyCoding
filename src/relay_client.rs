use std::{
    collections::HashMap,
    fs::File,
    io::BufReader,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::http::{
    HeaderMap, HeaderValue, Method, Request, Uri,
    header::{AUTHORIZATION, HOST, ORIGIN},
};
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Full};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::TokioExecutor,
};
use tokio::{
    net::TcpStream,
    sync::{mpsc, watch},
    task::AbortHandle,
    time::{sleep, timeout},
};
use tokio_tungstenite::{
    Connector, connect_async, connect_async_tls_with_config,
    tungstenite::{
        Message, client::IntoClientRequest, protocol::CloseFrame,
        protocol::frame::coding::CloseCode,
    },
};

use crate::tunnel::{
    DATA_FRAME_CHUNK_BYTES, Frame, PublicOrigin, WireRequest, WireResponse, WireWsClose,
    WireWsRejected, X_REAL_IP, asserted_client_ip, headers_from_wire, public_api_route_allowed,
    public_ws_route_allowed, relay_auth_header, remove_hop_by_hop, response_headers,
    strip_forwarding_headers, validate_relay_url,
};

const MAX_REQUEST_BODY_BYTES: usize = 32 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const INITIAL_RECONNECT_DELAY: Duration = Duration::from_millis(500);
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(30);

fn custom_tls_connector(custom_ca: Option<&Path>) -> anyhow::Result<Option<Connector>> {
    let Some(path) = custom_ca else {
        return Ok(None);
    };
    load_custom_tls_connector(path).map(Some)
}

pub struct Control {
    pub enabled: watch::Receiver<bool>,
    pub shutdown: watch::Receiver<bool>,
    pub custom_ca: Option<PathBuf>,
    pub on_connected: Arc<dyn Fn(bool) + Send + Sync>,
}

fn load_custom_tls_connector(path: &Path) -> anyhow::Result<Connector> {
    let mut roots = rustls::RootCertStore::empty();
    let mut reader = BufReader::new(
        File::open(path).map_err(|error| anyhow::anyhow!("无法打开 CA 文件：{error}"))?,
    );
    for cert in rustls_pemfile::certs(&mut reader) {
        roots
            .add(cert.map_err(|error| anyhow::anyhow!("无法解析 CA 证书：{error}"))?)
            .map_err(|error| anyhow::anyhow!("CA 证书无效：{error}"))?;
    }
    if roots.is_empty() {
        anyhow::bail!("CA 文件不包含证书");
    }
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let config = rustls::ClientConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .map_err(|error| anyhow::anyhow!("TLS 协议配置无效：{error}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Connector::Rustls(Arc::new(config)))
}

async fn connect_relay_tunnel(
    relay_url: &str,
    connector: Option<Connector>,
    auth: &HeaderValue,
    public_origin: &PublicOrigin,
) -> Result<
    (
        tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>,
        axum::http::Response<Option<Vec<u8>>>,
    ),
    tokio_tungstenite::tungstenite::Error,
> {
    let mut request = relay_url.into_client_request()?;
    request.headers_mut().insert(AUTHORIZATION, auth.clone());
    request
        .headers_mut()
        .insert(HOST, public_origin.authority().clone());
    if let Some(connector) = connector {
        connect_async_tls_with_config(request, None, false, Some(connector)).await
    } else {
        connect_async(request).await
    }
}

#[derive(Clone)]
struct Upstream {
    addr: SocketAddr,
    public_origin: Arc<PublicOrigin>,
    client: Client<HttpConnector, Full<Bytes>>,
}

struct StreamEntry {
    sender: mpsc::UnboundedSender<Frame>,
    abort: Option<AbortHandle>,
}

async fn run_once(
    websocket: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>,
    upstream: Upstream,
    mut enabled: watch::Receiver<bool>,
    mut shutdown: watch::Receiver<bool>,
) {
    let (mut sink, mut incoming) = websocket.split();
    let (outbound, mut outbound_rx) = mpsc::unbounded_channel::<Frame>();
    let streams: Arc<Mutex<HashMap<u64, StreamEntry>>> = Arc::new(Mutex::new(HashMap::new()));

    let mut writer = tokio::spawn(async move {
        while let Some(frame) = outbound_rx.recv().await {
            if sink
                .send(Message::Binary(frame.encode().into()))
                .await
                .is_err()
            {
                return;
            }
        }
        let _ = sink.close().await;
    });

    loop {
        tokio::select! {
            changed = enabled.changed() => {
                if changed.is_err() || !*enabled.borrow() {
                    break;
                }
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            message = incoming.next() => {
                match message {
                    Some(Ok(Message::Binary(bytes))) => {
                        match Frame::decode(&bytes) {
                            Ok(frame) => handle_frame(&upstream, &outbound, &streams, frame),
                            Err(error) => eprintln!("忽略无效公网转发帧：{error}"),
                        }
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Frame(_))) => {}
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Text(_))) => {
                        eprintln!("忽略非二进制的公网转发数据");
                    }
                    Some(Err(error)) => {
                        eprintln!("公网转发连接读取失败：{error}");
                        break;
                    }
                }
            }
        }
    }

    let entries: Vec<_> = streams
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .drain()
        .map(|(_, entry)| entry)
        .collect();
    for entry in entries {
        if let Some(abort) = entry.abort {
            abort.abort();
        }
    }
    drop(outbound);
    if timeout(Duration::from_secs(1), &mut writer).await.is_err() {
        writer.abort();
        let _ = writer.await;
    }
}

fn handle_frame(
    upstream: &Upstream,
    outbound: &mpsc::UnboundedSender<Frame>,
    streams: &Arc<Mutex<HashMap<u64, StreamEntry>>>,
    frame: Frame,
) {
    match frame {
        Frame::RequestHead { stream_id, request } => {
            let (sender, receiver) = mpsc::unbounded_channel();
            let task_outbound = outbound.clone();
            let task_streams = Arc::clone(streams);
            let task_upstream = upstream.clone();
            streams
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(
                    stream_id,
                    StreamEntry {
                        sender,
                        abort: None,
                    },
                );
            let task = tokio::spawn(async move {
                run_http_stream(
                    task_upstream,
                    stream_id,
                    request,
                    receiver,
                    task_outbound,
                    Arc::clone(&task_streams),
                )
                .await;
                task_streams
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(&stream_id);
            });
            if let Some(entry) = streams
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get_mut(&stream_id)
            {
                entry.abort = Some(task.abort_handle());
            }
        }
        Frame::WsOpen { stream_id, request } => {
            let (sender, receiver) = mpsc::unbounded_channel();
            let task_outbound = outbound.clone();
            let task_streams = Arc::clone(streams);
            let task_upstream = upstream.clone();
            streams
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(
                    stream_id,
                    StreamEntry {
                        sender,
                        abort: None,
                    },
                );
            let task = tokio::spawn(async move {
                run_ws_stream(
                    task_upstream,
                    stream_id,
                    request,
                    receiver,
                    task_outbound,
                    Arc::clone(&task_streams),
                )
                .await;
                task_streams
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(&stream_id);
            });
            if let Some(entry) = streams
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get_mut(&stream_id)
            {
                entry.abort = Some(task.abort_handle());
            }
        }
        Frame::RequestData { .. }
        | Frame::RequestEnd { .. }
        | Frame::WsText { .. }
        | Frame::WsBinary { .. }
        | Frame::WsPing { .. }
        | Frame::WsPong { .. }
        | Frame::WsClose { .. } => {
            let stream_id = frame.stream_id();
            let should_remove = matches!(
                frame,
                Frame::RequestEnd { .. } | Frame::WsClose { .. } | Frame::Cancel { .. }
            );
            let sender = streams
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(&stream_id)
                .map(|entry| entry.sender.clone());
            if let Some(sender) = sender {
                let _ = sender.send(frame);
            }
            if should_remove {
                streams
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(&stream_id);
            }
        }
        Frame::Cancel { stream_id } => {
            let entry = streams
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&stream_id);
            if let Some(entry) = entry
                && let Some(abort) = entry.abort
            {
                abort.abort();
            }
        }
        Frame::ResponseHead { .. }
        | Frame::ResponseData { .. }
        | Frame::ResponseEnd { .. }
        | Frame::Error { .. }
        | Frame::WsOpened { .. }
        | Frame::WsRejected { .. } => {
            eprintln!("忽略本机不应收到的转发帧：{frame:?}");
        }
    }
}

async fn run_http_stream(
    upstream: Upstream,
    stream_id: u64,
    request: WireRequest,
    mut receiver: mpsc::UnboundedReceiver<Frame>,
    outbound: mpsc::UnboundedSender<Frame>,
    streams: Arc<Mutex<HashMap<u64, StreamEntry>>>,
) {
    let body = match collect_request_body(&mut receiver).await {
        Ok(body) => body,
        Err(message) => {
            let _ = outbound.send(Frame::Error { stream_id, message });
            return;
        }
    };
    let (method, path_and_query, headers) = match upstream_request_parts(&upstream, &request, false)
    {
        Ok(parts) => parts,
        Err(message) => {
            let _ = outbound.send(Frame::Error { stream_id, message });
            return;
        }
    };
    let uri = match Uri::from_maybe_shared(format!("http://{}{path_and_query}", upstream.addr)) {
        Ok(uri) => uri,
        Err(_) => {
            let _ = outbound.send(Frame::Error {
                stream_id,
                message: "本机收到无效请求路径".to_string(),
            });
            return;
        }
    };
    let mut upstream_request = Request::builder()
        .method(method)
        .uri(uri)
        .body(Full::new(body))
        .expect("request builder");
    *upstream_request.headers_mut() = headers;

    let response = match upstream.client.request(upstream_request).await {
        Ok(response) => response,
        Err(error) => {
            let _ = outbound.send(Frame::Error {
                stream_id,
                message: format!("无法连接本地工作台：{error}"),
            });
            return;
        }
    };
    let (parts, mut body) = response.into_parts();
    let _ = outbound.send(Frame::ResponseHead {
        stream_id,
        response: WireResponse {
            status: parts.status.as_u16(),
            headers: response_headers(&parts.headers),
        },
    });
    while let Some(frame) = body.frame().await {
        match frame {
            Ok(frame) => {
                if let Ok(data) = frame.into_data() {
                    for chunk in data.chunks(DATA_FRAME_CHUNK_BYTES) {
                        if outbound
                            .send(Frame::ResponseData {
                                stream_id,
                                data: Bytes::copy_from_slice(chunk),
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
            Err(error) => {
                let _ = outbound.send(Frame::Error {
                    stream_id,
                    message: format!("本地工作台响应读取失败：{error}"),
                });
                return;
            }
        }
    }
    let _ = outbound.send(Frame::ResponseEnd { stream_id });
    streams
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&stream_id);
}

async fn collect_request_body(
    receiver: &mut mpsc::UnboundedReceiver<Frame>,
) -> Result<Bytes, String> {
    let mut body = Vec::new();
    loop {
        match receiver.recv().await {
            Some(Frame::RequestData { data, .. }) => {
                if body.len().saturating_add(data.len()) > MAX_REQUEST_BODY_BYTES {
                    return Err("请求体超过本机转发限制".to_string());
                }
                body.extend_from_slice(&data);
            }
            Some(Frame::RequestEnd { .. }) => return Ok(Bytes::from(body)),
            Some(Frame::Cancel { .. }) | None => return Err("请求已取消".to_string()),
            Some(_) => {}
        }
    }
}

async fn run_ws_stream(
    upstream: Upstream,
    stream_id: u64,
    request: WireRequest,
    mut receiver: mpsc::UnboundedReceiver<Frame>,
    outbound: mpsc::UnboundedSender<Frame>,
    streams: Arc<Mutex<HashMap<u64, StreamEntry>>>,
) {
    let (_, path, headers) = match upstream_request_parts(&upstream, &request, true) {
        Ok(parts) => parts,
        Err(error) => {
            let _ = outbound.send(Frame::Error {
                stream_id,
                message: error,
            });
            return;
        }
    };
    let ws_uri: Uri = match format!("ws://{}{path}", upstream.addr).parse() {
        Ok(uri) => uri,
        Err(_) => {
            let _ = outbound.send(Frame::Error {
                stream_id,
                message: "无法构造本地 WebSocket 地址".to_string(),
            });
            return;
        }
    };
    let ws_request = match ws_uri.into_client_request() {
        Ok(mut request) => {
            for name in headers.keys() {
                request.headers_mut().remove(name);
            }
            for (name, value) in headers.iter() {
                request.headers_mut().append(name.clone(), value.clone());
            }
            request
        }
        Err(_) => {
            let _ = outbound.send(Frame::Error {
                stream_id,
                message: "无法构造本地 WebSocket 握手".to_string(),
            });
            return;
        }
    };
    let tcp = match TcpStream::connect(upstream.addr).await {
        Ok(tcp) => tcp,
        Err(error) => {
            let _ = outbound.send(Frame::Error {
                stream_id,
                message: format!("无法连接本地 WebSocket：{error}"),
            });
            return;
        }
    };
    let (local_ws, _handshake) = match tokio_tungstenite::client_async(ws_request, tcp).await {
        Ok(connection) => connection,
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            let response = *response;
            let (parts, body) = response.into_parts();
            let rejected = WireWsRejected {
                status: parts.status.as_u16(),
                headers: response_headers(&parts.headers),
                body: body
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                    .unwrap_or_default(),
            };
            let _ = outbound.send(Frame::WsRejected {
                stream_id,
                response: rejected,
            });
            streams
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&stream_id);
            return;
        }
        Err(error) => {
            let _ = outbound.send(Frame::Error {
                stream_id,
                message: format!("本地 WebSocket 握手失败：{error}"),
            });
            return;
        }
    };
    if outbound.send(Frame::WsOpened { stream_id }).is_err() {
        return;
    }

    let (mut sink, mut source) = local_ws.split();
    loop {
        tokio::select! {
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
                        let close = CloseFrame {
                            code: CloseCode::from(close.code),
                            reason: close.reason.into(),
                        };
                        let _ = sink.send(Message::Close(Some(close))).await;
                        break;
                    }
                    Some(Frame::Cancel { .. }) | None => break,
                    Some(_) => {}
                }
            }
            message = source.next() => {
                match message {
                    Some(Ok(Message::Text(text))) => {
                        if outbound.send(Frame::WsText { stream_id, text: text.to_string() }).is_err() { break; }
                    }
                    Some(Ok(Message::Binary(data))) => {
                        if outbound.send(Frame::WsBinary { stream_id, data }).is_err() { break; }
                    }
                    Some(Ok(Message::Ping(data))) => {
                        if outbound.send(Frame::WsPing { stream_id, data }).is_err() { break; }
                    }
                    Some(Ok(Message::Pong(data))) => {
                        if outbound.send(Frame::WsPong { stream_id, data }).is_err() { break; }
                    }
                    Some(Ok(Message::Close(close))) => {
                        let close = close.map(|frame| WireWsClose {
                            code: u16::from(frame.code),
                            reason: frame.reason.to_string(),
                        });
                        let _ = outbound.send(Frame::WsClose {
                            stream_id,
                            close: close.unwrap_or(WireWsClose { code: 1000, reason: String::new() }),
                        });
                        break;
                    }
                    Some(Err(_)) | None => break,
                    Some(Ok(Message::Frame(_))) => {}
                }
            }
        }
    }
    let _ = sink.close().await;
    outbound
        .send(Frame::WsClose {
            stream_id,
            close: WireWsClose {
                code: 1000,
                reason: String::new(),
            },
        })
        .ok();
    streams
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&stream_id);
}

fn upstream_request_parts<'a>(
    upstream: &Upstream,
    request: &'a WireRequest,
    websocket: bool,
) -> Result<(Method, &'a str, HeaderMap), String> {
    let method = Method::from_bytes(request.method.as_bytes())
        .map_err(|_| "本机收到无效 HTTP 方法".to_string())?;
    let uri = request
        .uri
        .parse::<Uri>()
        .map_err(|_| "本机收到无效请求路径".to_string())?;
    let allowed = if websocket {
        public_ws_route_allowed(uri.path(), &method)
    } else {
        public_api_route_allowed(uri.path(), &method)
    };
    if !allowed
        || uri
            .path_and_query()
            .is_none_or(|path| path.as_str() != request.uri)
    {
        return Err("公网转发不允许此操作".to_string());
    }

    let mut headers = headers_from_wire(&request.headers);
    upstream
        .public_origin
        .validate_headers(&headers, &uri, websocket || method == Method::POST)?;
    let host = headers[HOST].clone();
    let origin = headers.get(ORIGIN).cloned();
    // This one IP was asserted by the authenticated relay, not by the browser.
    let ip = asserted_client_ip(&headers).ok_or_else(|| "公网转发缺少客户端 IP".to_string())?;
    strip_forwarding_headers(&mut headers);
    remove_hop_by_hop(&mut headers);
    let websocket_names: Vec<_> = headers
        .keys()
        .filter(|name| name.as_str().starts_with("sec-websocket-"))
        .cloned()
        .collect();
    for name in websocket_names {
        headers.remove(name);
    }
    headers.insert(HOST, host);
    if let Some(origin) = origin {
        headers.insert(ORIGIN, origin);
    }
    headers.insert(
        X_REAL_IP,
        HeaderValue::from_str(&ip.to_string()).expect("valid IP header"),
    );
    Ok((method, &request.uri, headers))
}

fn build_upstream(addr: SocketAddr, public_origin: &str) -> anyhow::Result<Upstream> {
    anyhow::ensure!(
        addr.ip().to_canonical().is_loopback(),
        "公网转发目标必须是内部回环地址"
    );
    let client = Client::builder(TokioExecutor::new()).build_http::<Full<Bytes>>();
    Ok(Upstream {
        addr,
        public_origin: Arc::new(PublicOrigin::parse(public_origin)?),
        client,
    })
}

pub async fn run(
    relay_url: String,
    upstream_addr: SocketAddr,
    public_origin: String,
    control: Control,
    relay_token: String,
) {
    let notify = Arc::clone(&control.on_connected);
    let config = validate_relay_url(&relay_url).and_then(|()| {
        Ok((
            build_upstream(upstream_addr, &public_origin)?,
            relay_auth_header(&relay_token)?,
        ))
    });
    let (upstream, auth) = match config {
        Ok(config) => config,
        Err(error) => {
            eprintln!("公网转发客户端配置无效：{error:#}");
            notify(false);
            return;
        }
    };
    let mut enabled = control.enabled.clone();
    let mut shutdown = control.shutdown.clone();
    let mut reconnect_delay = INITIAL_RECONNECT_DELAY;
    let tls_connector = match custom_tls_connector(control.custom_ca.as_deref()) {
        Ok(connector) => connector,
        Err(error) => {
            eprintln!("无法加载自定义 relay CA：{error:#}");
            notify(false);
            return;
        }
    };

    loop {
        if !*enabled.borrow() || *shutdown.borrow() {
            notify(false);
            return;
        }

        let connected = tokio::select! {
            result = timeout(CONNECT_TIMEOUT, connect_relay_tunnel(&relay_url, tls_connector.clone(), &auth, &upstream.public_origin)) => {
                match result {
                    Ok(Ok((websocket, _))) => Some(websocket),
                    Ok(Err(error)) => {
                        eprintln!("连接公网转发服务器失败：{error}");
                        None
                    }
                    Err(_) => {
                        eprintln!("连接公网转发服务器超时：{relay_url}");
                        None
                    }
                }
            }
            changed = enabled.changed() => {
                if changed.is_err() || !*enabled.borrow() {
                    notify(false);
                    return;
                }
                None
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    notify(false);
                    return;
                }
                None
            }
        };

        if let Some(websocket) = connected {
            reconnect_delay = INITIAL_RECONNECT_DELAY;
            notify(true);
            eprintln!("已连接公网转发服务器：{relay_url}");
            run_once(
                websocket,
                upstream.clone(),
                enabled.clone(),
                shutdown.clone(),
            )
            .await;
            notify(false);
            eprintln!("与公网转发服务器的连接已断开，稍后重试");
        }

        if !*enabled.borrow() || *shutdown.borrow() {
            notify(false);
            return;
        }
        tokio::select! {
            _ = sleep(reconnect_delay) => {}
            changed = enabled.changed() => {
                if changed.is_err() || !*enabled.borrow() {
                    notify(false);
                    return;
                }
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    notify(false);
                    return;
                }
            }
        }
        reconnect_delay = (reconnect_delay * 2).min(MAX_RECONNECT_DELAY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use axum::http::header::ORIGIN;

    fn test_upstream() -> Upstream {
        build_upstream(
            "127.0.0.1:4000".parse().unwrap(),
            "https://remote.example:3397",
        )
        .unwrap()
    }

    fn test_request(method: &str, path: &str) -> WireRequest {
        WireRequest {
            method: method.into(),
            uri: path.into(),
            headers: vec![
                ("host".into(), "Remote.Example:3397".into()),
                ("origin".into(), "https://remote.example:3397".into()),
                ("authorization".into(), "Bearer token".into()),
                ("x-real-ip".into(), "192.0.2.1".into()),
                ("forwarded".into(), "for=192.0.2.2".into()),
                ("x-forwarded-for".into(), "192.0.2.3".into()),
                ("true-client-ip".into(), "192.0.2.4".into()),
            ],
        }
    }

    #[tokio::test]
    async fn preserve_validated_public_headers_and_path_without_forwarding_spoofed_identity() {
        let upstream = test_upstream();
        let request = test_request("GET", "/api/git/diff?path=%2Ftmp%2Fproject&sha=abc");
        let (_, path, headers) = upstream_request_parts(&upstream, &request, false).unwrap();
        assert_eq!(path, request.uri);
        assert_eq!(headers.get(HOST).unwrap(), "Remote.Example:3397");
        assert_eq!(headers.get(ORIGIN).unwrap(), "https://remote.example:3397");
        assert_eq!(headers.get("authorization").unwrap(), "Bearer token");
        assert_eq!(headers.get("x-real-ip").unwrap(), "192.0.2.1");
        assert!(!headers.contains_key("forwarded"));
        assert!(!headers.contains_key("x-forwarded-for"));
        assert!(!headers.contains_key("true-client-ip"));
    }

    #[tokio::test]
    async fn frame_guard_requires_public_host_and_the_supplied_origin() {
        let upstream = test_upstream();
        let mut request = test_request("GET", "/ws");
        assert!(upstream_request_parts(&upstream, &request, true).is_ok());
        request.headers.retain(|(name, _)| name != "origin");
        assert!(upstream_request_parts(&upstream, &request, true).is_err());
        request.uri = "/api/pair/info".into();
        assert!(upstream_request_parts(&upstream, &request, false).is_ok());
        request.headers[0].1 = "127.0.0.1:4000".into();
        assert!(upstream_request_parts(&upstream, &request, false).is_err());
    }

    #[tokio::test]
    async fn new_client_does_not_fall_back_to_the_legacy_relay_path() {
        use crate::tunnel::TUNNEL_PATH;
        use axum::{Router, http::StatusCode, routing::get};
        use tokio_tungstenite::tungstenite::Error;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let legacy = Router::new().route(
            "/__myserver/tunnel",
            get(|| async { StatusCode::IM_A_TEAPOT }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, legacy).await.unwrap() });
        let auth = relay_auth_header("abcdefghijklmnopqrstuvwxyz123456").unwrap();
        let public_origin = PublicOrigin::parse(&format!("http://{addr}")).unwrap();
        let url = format!("ws://{addr}{TUNNEL_PATH}");
        assert!(validate_relay_url(&url).is_ok());
        assert!(matches!(
            connect_relay_tunnel(&url, None, &auth, &public_origin).await,
            Err(Error::Http(response)) if response.status() == StatusCode::NOT_FOUND
        ));
        assert!(validate_relay_url(&format!("ws://{addr}/__myserver/tunnel")).is_err());
        server.abort();
    }

    #[tokio::test]
    async fn frame_guard_rejects_local_privileges_and_absolute_uris() {
        let upstream = test_upstream();
        for (method, path, websocket) in [
            ("GET", "/api/local/session", false),
            ("POST", "/api/git", false),
            ("GET", "/api/remote/settings", false),
            ("GET", "/ws/other", true),
            ("GET", "https://remote.example:3397/ws", true),
        ] {
            let request = test_request(method, path);
            assert!(
                upstream_request_parts(&upstream, &request, websocket).is_err(),
                "{method} {path}"
            );
        }
    }
}
