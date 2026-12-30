use std::net::IpAddr;

use axum::http::{
    HeaderMap, HeaderName, HeaderValue, Method, Uri,
    header::{
        CONNECTION, HOST, ORIGIN, PROXY_AUTHENTICATE, PROXY_AUTHORIZATION, TE, TRAILER,
        TRANSFER_ENCODING, UPGRADE,
    },
    uri::Authority,
};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use url::Url;

pub const TUNNEL_PATH: &str = "/__myserver/remote-tunnel";
#[allow(dead_code)] // Served by the relay, not the app's private upstream.
pub const RELAY_INFO_PATH: &str = "/__myserver/relay-info";
pub const RELAY_TOKEN_ENV: &str = "MYSERVER_RELAY_TOKEN";
pub const X_REAL_IP: HeaderName = HeaderName::from_static("x-real-ip");

pub fn relay_auth_header(token: &str) -> anyhow::Result<HeaderValue> {
    let unpadded = token.trim_end_matches('=');
    anyhow::ensure!(
        token.len() >= 32
            && !unpadded.is_empty()
            && unpadded.bytes().all(|byte| byte.is_ascii_alphanumeric()
                || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'+' | b'/')),
        "{RELAY_TOKEN_ENV} 必须是至少 32 个字符的 Bearer 令牌"
    );
    let mut value = HeaderValue::from_str(&format!("Bearer {token}"))?;
    value.set_sensitive(true);
    Ok(value)
}

#[allow(dead_code)] // The relay verifies the header; the client only constructs it.
pub fn relay_auth_matches(headers: &HeaderMap, expected: &HeaderValue) -> bool {
    use subtle::ConstantTimeEq;

    let Some(provided) = single_header(headers, &axum::http::header::AUTHORIZATION) else {
        return false;
    };
    let Some((scheme, token)) = provided.split_once(' ') else {
        return false;
    };
    expected
        .as_bytes()
        .strip_prefix(b"Bearer ")
        .is_some_and(|expected_token| {
            scheme.eq_ignore_ascii_case("Bearer")
                && bool::from(token.as_bytes().ct_eq(expected_token))
        })
}

#[allow(dead_code)] // The application validates its relay URL; the relay only serves the route.
pub fn validate_relay_url(value: &str) -> anyhow::Result<()> {
    let uri = value
        .parse::<Uri>()
        .map_err(|_| anyhow::anyhow!("公网 relay URL 无效"))?;
    let loopback = uri.host().is_some_and(|host| {
        host.trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.to_canonical().is_loopback())
    });
    anyhow::ensure!(
        matches!(uri.scheme_str(), Some("wss")) || (uri.scheme_str() == Some("ws") && loopback),
        "公网 relay 必须使用 wss://；只有回环 IP 可使用 ws://"
    );
    anyhow::ensure!(
        uri.authority()
            .is_some_and(|authority| !authority.as_str().contains('@'))
            && uri.path() == TUNNEL_PATH
            && uri.query().is_none()
            && !value.contains('#'),
        "公网 relay URL 必须使用专用路径 {TUNNEL_PATH}，且不含凭据、查询或片段"
    );
    Ok(())
}

pub fn public_api_route_allowed(path: &str, method: &Method) -> bool {
    matches!(
        (method, path),
        (&Method::POST, "/api/pair")
            | (
                &Method::GET,
                "/api/pair/info"
                    | "/api/remote/sessions"
                    | "/api/git"
                    | "/api/git/diff"
                    | "/api/commit/file"
                    | "/api/timeline"
                    | "/api/head"
                    | "/api/commit",
            )
    )
}

pub fn public_ws_route_allowed(path: &str, method: &Method) -> bool {
    *method == Method::GET && matches!(path, "/ws" | "/ws/events")
}

#[derive(Debug)]
pub struct PublicOrigin {
    scheme: String,
    authority: HeaderValue,
    host: String,
    port: u16,
}

impl PublicOrigin {
    pub fn parse(value: &str) -> anyhow::Result<Self> {
        let url = Url::parse(value).map_err(|_| anyhow::anyhow!("无效的公网 origin"))?;
        let Some((_, raw_authority)) = value.split_once("://") else {
            anyhow::bail!("公网 origin 只能是 http(s)://主机[:端口]");
        };
        let raw_authority = raw_authority.strip_suffix('/').unwrap_or(raw_authority);
        anyhow::ensure!(
            raw_authority.parse::<Authority>().is_ok()
                && !raw_authority.contains('@')
                && matches!(url.scheme(), "http" | "https"),
            "公网 origin 只能是 http(s)://主机[:端口]"
        );
        let host = url
            .host_str()
            .ok_or_else(|| anyhow::anyhow!("公网 origin 缺少主机名"))?;
        let authority = match url.port() {
            Some(port) => HeaderValue::from_str(&format!("{host}:{port}"))?,
            None => HeaderValue::from_str(host)?,
        };
        Ok(Self {
            scheme: url.scheme().to_string(),
            authority,
            host: host.to_string(),
            port: url
                .port_or_known_default()
                .expect("http(s) always has a default port"),
        })
    }

    #[allow(dead_code)] // Used by the client when dialing a relay override.
    pub fn authority(&self) -> &HeaderValue {
        &self.authority
    }

    fn authority_matches(&self, value: &str) -> bool {
        let Ok(authority) = value.parse::<Authority>() else {
            return false;
        };
        if value.contains('@') || !authority.host().eq_ignore_ascii_case(&self.host) {
            return false;
        }
        if value.eq_ignore_ascii_case(authority.host()) {
            self.port == if self.scheme == "https" { 443 } else { 80 }
        } else {
            authority.port_u16() == Some(self.port)
        }
    }

    pub fn validate_headers<'a>(
        &self,
        headers: &'a HeaderMap,
        uri: &'a Uri,
        require_origin: bool,
    ) -> Result<&'a str, &'static str> {
        let host = single_header(headers, &HOST);
        let authority = uri.authority().map(Authority::as_str);
        if (headers.contains_key(HOST) && host.is_none())
            || host.is_some_and(|value| !self.authority_matches(value))
            || authority.is_some_and(|value| !self.authority_matches(value))
        {
            return Err("请求主机不受允许");
        }
        let host = host.or(authority).ok_or("请求主机不受允许")?;
        let origin = single_header(headers, &ORIGIN);
        if (origin.is_none() && (require_origin || headers.contains_key(ORIGIN)))
            || origin.is_some_and(|value| {
                !value.split_once("://").is_some_and(|(scheme, authority)| {
                    scheme.eq_ignore_ascii_case(&self.scheme)
                        && self.authority_matches(authority.strip_suffix('/').unwrap_or(authority))
                })
            })
        {
            return Err("请求来源不受允许");
        }
        Ok(host)
    }
}

pub fn single_header<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

pub fn asserted_client_ip(headers: &HeaderMap) -> Option<IpAddr> {
    single_header(headers, &X_REAL_IP)
        .and_then(|value| value.trim().parse::<IpAddr>().ok())
        .map(|ip| ip.to_canonical())
}

pub fn strip_forwarding_headers(headers: &mut HeaderMap) {
    let names: Vec<_> = headers
        .keys()
        .filter(|name| {
            let name = name.as_str();
            name.starts_with("x-forwarded-")
                || name.starts_with("x-original-forwarded-")
                || matches!(
                    name,
                    "forwarded"
                        | "x-real-ip"
                        | "x-client-ip"
                        | "client-ip"
                        | "true-client-ip"
                        | "x-originating-ip"
                        | "x-remote-ip"
                        | "x-cluster-client-ip"
                        | "cf-connecting-ip"
                        | "cf-connecting-ipv6"
                        | "fastly-client-ip"
                        | "x-azure-clientip"
                        | "x-appengine-user-ip"
                )
        })
        .cloned()
        .collect();
    for name in names {
        headers.remove(name);
    }
}

const KIND_REQUEST_HEAD: u8 = 1;
const KIND_REQUEST_DATA: u8 = 2;
const KIND_REQUEST_END: u8 = 3;
const KIND_RESPONSE_HEAD: u8 = 4;
const KIND_RESPONSE_DATA: u8 = 5;
const KIND_RESPONSE_END: u8 = 6;
const KIND_ERROR: u8 = 7;
const KIND_WS_OPEN: u8 = 8;
const KIND_WS_OPENED: u8 = 9;
const KIND_WS_REJECTED: u8 = 10;
const KIND_WS_TEXT: u8 = 11;
const KIND_WS_BINARY: u8 = 12;
const KIND_WS_PING: u8 = 13;
const KIND_WS_PONG: u8 = 14;
const KIND_WS_CLOSE: u8 = 15;
const KIND_CANCEL: u8 = 16;

pub const MAX_TUNNEL_FRAME_BYTES: usize = 16 * 1024 * 1024;
pub const DATA_FRAME_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireRequest {
    pub method: String,
    pub uri: String,
    pub headers: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireWsRejected {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireWsClose {
    pub code: u16,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub enum Frame {
    RequestHead {
        stream_id: u64,
        request: WireRequest,
    },
    RequestData {
        stream_id: u64,
        data: Bytes,
    },
    RequestEnd {
        stream_id: u64,
    },
    ResponseHead {
        stream_id: u64,
        response: WireResponse,
    },
    ResponseData {
        stream_id: u64,
        data: Bytes,
    },
    ResponseEnd {
        stream_id: u64,
    },
    Error {
        stream_id: u64,
        message: String,
    },
    WsOpen {
        stream_id: u64,
        request: WireRequest,
    },
    WsOpened {
        stream_id: u64,
    },
    WsRejected {
        stream_id: u64,
        response: WireWsRejected,
    },
    WsText {
        stream_id: u64,
        text: String,
    },
    WsBinary {
        stream_id: u64,
        data: Bytes,
    },
    WsPing {
        stream_id: u64,
        data: Bytes,
    },
    WsPong {
        stream_id: u64,
        data: Bytes,
    },
    WsClose {
        stream_id: u64,
        close: WireWsClose,
    },
    Cancel {
        stream_id: u64,
    },
}

impl Frame {
    pub fn stream_id(&self) -> u64 {
        match self {
            Self::RequestHead { stream_id, .. }
            | Self::RequestData { stream_id, .. }
            | Self::RequestEnd { stream_id }
            | Self::ResponseHead { stream_id, .. }
            | Self::ResponseData { stream_id, .. }
            | Self::ResponseEnd { stream_id }
            | Self::Error { stream_id, .. }
            | Self::WsOpen { stream_id, .. }
            | Self::WsOpened { stream_id }
            | Self::WsRejected { stream_id, .. }
            | Self::WsText { stream_id, .. }
            | Self::WsBinary { stream_id, .. }
            | Self::WsPing { stream_id, .. }
            | Self::WsPong { stream_id, .. }
            | Self::WsClose { stream_id, .. }
            | Self::Cancel { stream_id } => *stream_id,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let (kind, stream_id, payload) = match self {
            Self::RequestHead { stream_id, request } => {
                (KIND_REQUEST_HEAD, *stream_id, json_bytes(request))
            }
            Self::RequestData { stream_id, data } => (KIND_REQUEST_DATA, *stream_id, data.to_vec()),
            Self::RequestEnd { stream_id } => (KIND_REQUEST_END, *stream_id, Vec::new()),
            Self::ResponseHead {
                stream_id,
                response,
            } => (KIND_RESPONSE_HEAD, *stream_id, json_bytes(response)),
            Self::ResponseData { stream_id, data } => {
                (KIND_RESPONSE_DATA, *stream_id, data.to_vec())
            }
            Self::ResponseEnd { stream_id } => (KIND_RESPONSE_END, *stream_id, Vec::new()),
            Self::Error { stream_id, message } => {
                (KIND_ERROR, *stream_id, message.as_bytes().to_vec())
            }
            Self::WsOpen { stream_id, request } => (KIND_WS_OPEN, *stream_id, json_bytes(request)),
            Self::WsOpened { stream_id } => (KIND_WS_OPENED, *stream_id, Vec::new()),
            Self::WsRejected {
                stream_id,
                response,
            } => (KIND_WS_REJECTED, *stream_id, json_bytes(response)),
            Self::WsText { stream_id, text } => {
                (KIND_WS_TEXT, *stream_id, text.as_bytes().to_vec())
            }
            Self::WsBinary { stream_id, data } => (KIND_WS_BINARY, *stream_id, data.to_vec()),
            Self::WsPing { stream_id, data } => (KIND_WS_PING, *stream_id, data.to_vec()),
            Self::WsPong { stream_id, data } => (KIND_WS_PONG, *stream_id, data.to_vec()),
            Self::WsClose { stream_id, close } => (KIND_WS_CLOSE, *stream_id, json_bytes(close)),
            Self::Cancel { stream_id } => (KIND_CANCEL, *stream_id, Vec::new()),
        };
        let mut encoded = Vec::with_capacity(9 + payload.len());
        encoded.push(kind);
        encoded.extend_from_slice(&stream_id.to_be_bytes());
        encoded.extend_from_slice(&payload);
        encoded
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 9 {
            return Err("tunnel 帧长度不足".to_string());
        }
        if bytes.len() > MAX_TUNNEL_FRAME_BYTES {
            return Err("tunnel 帧过大".to_string());
        }
        let kind = bytes[0];
        let stream_id = u64::from_be_bytes(bytes[1..9].try_into().unwrap());
        let payload = &bytes[9..];
        let frame = match kind {
            KIND_REQUEST_HEAD => Self::RequestHead {
                stream_id,
                request: parse_json(payload)?,
            },
            KIND_REQUEST_DATA => Self::RequestData {
                stream_id,
                data: Bytes::copy_from_slice(payload),
            },
            KIND_REQUEST_END => Self::RequestEnd { stream_id },
            KIND_RESPONSE_HEAD => Self::ResponseHead {
                stream_id,
                response: parse_json(payload)?,
            },
            KIND_RESPONSE_DATA => Self::ResponseData {
                stream_id,
                data: Bytes::copy_from_slice(payload),
            },
            KIND_RESPONSE_END => Self::ResponseEnd { stream_id },
            KIND_ERROR => Self::Error {
                stream_id,
                message: String::from_utf8_lossy(payload).into_owned(),
            },
            KIND_WS_OPEN => Self::WsOpen {
                stream_id,
                request: parse_json(payload)?,
            },
            KIND_WS_OPENED => Self::WsOpened { stream_id },
            KIND_WS_REJECTED => Self::WsRejected {
                stream_id,
                response: parse_json(payload)?,
            },
            KIND_WS_TEXT => Self::WsText {
                stream_id,
                text: String::from_utf8_lossy(payload).into_owned(),
            },
            KIND_WS_BINARY => Self::WsBinary {
                stream_id,
                data: Bytes::copy_from_slice(payload),
            },
            KIND_WS_PING => Self::WsPing {
                stream_id,
                data: Bytes::copy_from_slice(payload),
            },
            KIND_WS_PONG => Self::WsPong {
                stream_id,
                data: Bytes::copy_from_slice(payload),
            },
            KIND_WS_CLOSE => Self::WsClose {
                stream_id,
                close: parse_json(payload)?,
            },
            KIND_CANCEL => Self::Cancel { stream_id },
            _ => return Err(format!("未知 tunnel 帧类型：{kind}")),
        };
        Ok(frame)
    }
}

fn json_bytes<T: Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_vec(value).expect("tunnel 控制帧序列化失败")
}

fn parse_json<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Result<T, String> {
    serde_json::from_slice(bytes).map_err(|error| format!("tunnel 控制帧解析失败：{error}"))
}

pub fn wire_headers(headers: &HeaderMap, strip_websocket: bool) -> Vec<(String, String)> {
    let mut result = Vec::new();
    let connection_headers = connection_headers(headers);
    for name in headers.keys() {
        if is_hop_by_hop(name)
            || connection_headers.contains(name)
            || (strip_websocket && name.as_str().starts_with("sec-websocket-"))
        {
            continue;
        }
        for value in headers.get_all(name) {
            if let Ok(text) = value.to_str() {
                result.push((name.as_str().to_string(), text.to_string()));
            }
        }
    }
    result
}

#[allow(dead_code)]
pub fn response_headers(headers: &HeaderMap) -> Vec<(String, String)> {
    wire_headers(headers, false)
}

pub fn headers_from_wire(values: &[(String, String)]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in values {
        let Ok(name) = HeaderName::from_bytes(name.as_bytes()) else {
            continue;
        };
        let Ok(value) = HeaderValue::from_str(value) else {
            continue;
        };
        headers.append(name, value);
    }
    headers
}

fn connection_headers(headers: &HeaderMap) -> Vec<HeaderName> {
    headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| name.trim().parse::<HeaderName>().ok())
        .collect()
}

pub fn remove_hop_by_hop(headers: &mut HeaderMap) {
    for name in connection_headers(headers) {
        headers.remove(name);
    }
    headers.remove(CONNECTION);
    headers.remove(HeaderName::from_static("keep-alive"));
    headers.remove(PROXY_AUTHENTICATE);
    headers.remove(PROXY_AUTHORIZATION);
    headers.remove(TE);
    headers.remove(TRAILER);
    headers.remove(TRANSFER_ENCODING);
    headers.remove(UPGRADE);
}

fn is_hop_by_hop(name: &HeaderName) -> bool {
    name == CONNECTION
        || name == PROXY_AUTHENTICATE
        || name == PROXY_AUTHORIZATION
        || name == TE
        || name == TRAILER
        || name == TRANSFER_ENCODING
        || name == UPGRADE
        || name.as_str().eq_ignore_ascii_case("keep-alive")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_without_changing_stream_or_payload() {
        let frames = vec![
            Frame::RequestHead {
                stream_id: 7,
                request: WireRequest {
                    method: "POST".into(),
                    uri: "/api/local/projects".into(),
                    headers: vec![("host".into(), "example.test".into())],
                },
            },
            Frame::RequestData {
                stream_id: 7,
                data: Bytes::from_static(b"hello"),
            },
            Frame::ResponseHead {
                stream_id: 7,
                response: WireResponse {
                    status: 200,
                    headers: vec![("content-type".into(), "application/json".into())],
                },
            },
            Frame::WsText {
                stream_id: 8,
                text: "{\"type\":\"heartbeat\"}".into(),
            },
            Frame::WsClose {
                stream_id: 8,
                close: WireWsClose {
                    code: 1000,
                    reason: "done".into(),
                },
            },
        ];
        for frame in frames {
            let decoded = Frame::decode(&frame.encode()).unwrap();
            assert_eq!(format!("{decoded:?}"), format!("{frame:?}"));
        }
    }

    #[test]
    fn deploy_credential_requires_at_least_32_valid_bearer_characters() {
        assert!(relay_auth_header(&"a".repeat(31)).is_err());
        assert!(relay_auth_header(&"a".repeat(32)).unwrap().is_sensitive());
        assert!(relay_auth_header(&format!("{} x", "a".repeat(32))).is_err());
        assert!(relay_auth_header(&"界".repeat(32)).is_err());
    }

    #[test]
    fn remote_relay_url_requires_new_path_and_encrypted_non_loopback_connection() {
        assert!(validate_relay_url(&format!("wss://remote.example{TUNNEL_PATH}")).is_ok());
        assert!(validate_relay_url(&format!("ws://127.0.0.1:4001{TUNNEL_PATH}")).is_ok());
        assert!(validate_relay_url(&format!("ws://[::1]:4001{TUNNEL_PATH}")).is_ok());
        assert!(validate_relay_url(&format!("ws://remote.example{TUNNEL_PATH}")).is_err());
        assert!(validate_relay_url("wss://remote.example/__myserver/tunnel").is_err());
        assert!(
            validate_relay_url(&format!("wss://remote.example{TUNNEL_PATH}?secret=value")).is_err()
        );
        assert!(
            validate_relay_url(&format!("wss://remote.example{TUNNEL_PATH}#fragment")).is_err()
        );
        assert!(validate_relay_url(&format!("wss://user@remote.example{TUNNEL_PATH}")).is_err());
    }

    #[test]
    fn wire_headers_strip_hop_by_hop_and_websocket_handshake_fields() {
        let mut headers = HeaderMap::new();
        headers.insert("host", HeaderValue::from_static("example.test"));
        headers.insert("connection", HeaderValue::from_static("upgrade, x-private"));
        headers.insert("x-private", HeaderValue::from_static("hop-only"));
        headers.insert("upgrade", HeaderValue::from_static("websocket"));
        headers.insert("sec-websocket-key", HeaderValue::from_static("abc"));
        headers.append("set-cookie", HeaderValue::from_static("a=1"));
        headers.append("set-cookie", HeaderValue::from_static("b=2"));

        let wire = wire_headers(&headers, true);
        assert_eq!(
            wire,
            vec![
                ("host".to_string(), "example.test".to_string()),
                ("set-cookie".to_string(), "a=1".to_string()),
                ("set-cookie".to_string(), "b=2".to_string()),
            ]
        );
    }
}
