use axum::http::{
    HeaderMap, HeaderName, HeaderValue,
    header::{
        CONNECTION, PROXY_AUTHENTICATE, PROXY_AUTHORIZATION, TE, TRAILER, TRANSFER_ENCODING,
        UPGRADE,
    },
};
use bytes::Bytes;
use serde::{Deserialize, Serialize};

#[allow(dead_code)]
pub const TUNNEL_PATH: &str = "/__myserver/tunnel";
#[allow(dead_code)]
pub const RELAY_INFO_PATH: &str = "/__myserver/relay-info";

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
    for name in headers.keys() {
        if is_hop_by_hop(name) || (strip_websocket && name.as_str().starts_with("sec-websocket-")) {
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

#[allow(dead_code)]
pub fn remove_hop_by_hop(headers: &mut HeaderMap) {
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
    fn wire_headers_strip_hop_by_hop_and_websocket_handshake_fields() {
        let mut headers = HeaderMap::new();
        headers.insert("host", HeaderValue::from_static("example.test"));
        headers.insert("connection", HeaderValue::from_static("upgrade"));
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
