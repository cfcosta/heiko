//! Scripted local HTTP/1.1 responses and independent wire captures.
//! Each connection serves one request with a fixed Content-Length.

use std::{
    collections::HashMap,
    io,
    sync::{Arc, Mutex},
};

use heiko_ai::http::Dialer;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use url::Url;

/// Plain TCP dialer for local mock HTTP servers in tests.
#[derive(Clone, Copy)]
pub struct PlainTcp;

impl Dialer for PlainTcp {
    type Stream = TcpStream;

    async fn dial(&self, url: &Url) -> io::Result<Self::Stream> {
        let host = match url.host() {
            Some(url::Host::Ipv4(host)) if host.is_loopback() => host,
            _ => {
                return Err(io::Error::other(
                    "test dialer only accepts loopback IPv4",
                ));
            }
        };
        let port = url.port_or_known_default().unwrap_or(80);
        TcpStream::connect((host, port)).await
    }
}

/// An HTTP request captured by a local mock TCP server.
#[derive(Debug, Clone)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub headers: HashMap<String, String>,
    pub body: String,
}

/// A scripted HTTP reply for [`spawn_mock_server`].
pub struct MockReply {
    pub status: u16,
    pub content_type: &'static str,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl MockReply {
    pub fn json(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            content_type: "application/json",
            headers: Vec::new(),
            body: body.into(),
        }
    }

    pub fn json_with_headers(
        status: u16,
        headers: Vec<(String, String)>,
        body: impl Into<String>,
    ) -> Self {
        Self {
            status,
            content_type: "application/json",
            headers,
            body: body.into(),
        }
    }

    pub fn sse(body: impl Into<String>) -> Self {
        Self {
            status: 200,
            content_type: "text/event-stream",
            headers: Vec::new(),
            body: body.into(),
        }
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        402 => "Payment Required",
        403 => "Forbidden",
        429 => "Too Many Requests",
        _ => "Error",
    }
}

pub async fn write_http_reply(socket: &mut TcpStream, reply: &MockReply) {
    let reason = reason_phrase(reply.status);
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\n\
         Content-Length: {}\r\nConnection: close\r\n",
        reply.status,
        reply.content_type,
        reply.body.len()
    );
    for (k, v) in &reply.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    socket.write_all(head.as_bytes()).await.unwrap();
    socket.write_all(reply.body.as_bytes()).await.unwrap();
    let _ = socket.shutdown().await;
}

/// Reads a single HTTP/1.1 request (headers + `Content-Length` body) from
/// `socket`.
pub async fn read_http_request(socket: &mut TcpStream) -> RecordedRequest {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end;
    loop {
        let n = socket.read(&mut chunk).await.unwrap();
        assert!(n > 0, "unexpected EOF reading HTTP request");
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
    }
    let head = String::from_utf8_lossy(&buf[..header_end - 4]);
    let mut lines = head.lines();
    let request_line = lines.next().unwrap();
    let method = request_line.split_whitespace().next().unwrap().to_owned();
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .to_owned();
    let mut headers = HashMap::new();
    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_owned();
            if key == "content-length" {
                content_len = val.parse().unwrap_or(0);
            }
            headers.insert(key, val);
        }
    }
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_len {
        let n = socket.read(&mut chunk).await.unwrap();
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    RecordedRequest {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body[..content_len]).into_owned(),
    }
}

/// Spawns a local mock HTTP server answering `replies` in sequence.
pub async fn spawn_mock_server(
    replies: Vec<MockReply>,
) -> (u16, Arc<Mutex<Vec<RecordedRequest>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_out = recorded.clone();
    tokio::spawn(async move {
        for reply in replies {
            let (mut socket, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut socket).await;
            recorded.lock().unwrap().push(req);
            write_http_reply(&mut socket, &reply).await;
        }
    });
    (port, recorded_out)
}

/// Spawns a single-request local mock HTTP server.
pub async fn spawn_one_shot_server(
    status: u16,
    content_type: &'static str,
    response_body: String,
) -> (u16, Arc<Mutex<Option<RecordedRequest>>>) {
    let reply = MockReply {
        status,
        content_type,
        headers: Vec::new(),
        body: response_body,
    };
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let recorded = Arc::new(Mutex::new(None));
    let recorded_out = recorded.clone();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let req = read_http_request(&mut socket).await;
        *recorded.lock().unwrap() = Some(req);
        write_http_reply(&mut socket, &reply).await;
    });
    (port, recorded_out)
}
