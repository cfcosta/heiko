//! An agent's streams (ADR 0037): server-sent events or a websocket
//! that the host keeps open while the agent's live version declares it.
//! Each frame goes to the trigger's `parse`, in Luau, which says what
//! event, if any, it is.
//!
//! The connection is the host's, never Luau's. It opens with the
//! trigger's headers, their secrets put in, and opens again whenever it
//! drops, waiting longer each time it fails ([`wait`]: 1 s, doubling, at
//! most 5 min, with jitter). Server-sent events send `Last-Event-ID` as
//! they open again, once the server gave an id. A frame longer than
//! [`MAX_FRAME`] is dropped; an event whose id `parse` gave among the
//! last [`RECENT`] does not fire again.

use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

use base64::Engine;
use futures_util::StreamExt;
use heiko_ai::{
    http::Dialer,
    retry::{RetryPolicy, jitter},
    sse::{SseDecoder, SseFrame},
};
use heiko_net::http;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        client::IntoClientRequest,
        protocol::WebSocketConfig,
    },
};

use crate::{StreamVia, TriggerKind};

/// The longest frame `parse` reads; a longer one is dropped.
pub const MAX_FRAME: usize = 256 * 1024;

/// How many of the ids `parse` gave a stream keeps, against repeats.
pub const RECENT: usize = 1000;

/// How long a stream waits to open again after its first failure.
pub const FIRST_WAIT: Duration = Duration::from_secs(1);

/// The longest a stream waits to open again.
pub const LONGEST_WAIT: Duration = Duration::from_secs(300);

/// How long opening a stream may take.
const OPEN_LIMIT: Duration = Duration::from_secs(30);

/// The longest websocket message read at all: past it, the connection
/// fails and opens again.
const MAX_MESSAGE: usize = 4 * MAX_FRAME;

/// What heiko keeps of one stream across restarts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Streamed {
    /// What it reads: a stream that changes starts over.
    pub kind: TriggerKind,
    /// The id the server last gave, sent as `Last-Event-ID` when it
    /// opens again.
    #[serde(default)]
    pub last_id: Option<String>,
    /// The ids of the events it fired last, oldest first.
    #[serde(default)]
    pub recent: VecDeque<String>,
    /// The state `parse` keeps, from frame to frame.
    #[serde(default = "empty")]
    pub state: Value,
    /// Why it last failed: its connection, or `parse`.
    #[serde(default)]
    pub error: Option<String>,
}

fn empty() -> Value {
    json!({})
}

impl Streamed {
    /// A stream of `kind` not opened yet.
    pub fn new(kind: TriggerKind) -> Self {
        Self {
            kind,
            last_id: None,
            recent: VecDeque::new(),
            state: empty(),
            error: None,
        }
    }

    /// Whether `id` is new to it: if so, it is noted.
    pub fn fresh(&mut self, id: &str) -> bool {
        if self.recent.iter().any(|seen| seen == id) {
            return false;
        }
        self.recent.push_back(id.to_owned());
        while self.recent.len() > RECENT {
            self.recent.pop_front();
        }
        true
    }
}

/// How long a stream that failed `failures` times in a row waits before
/// it opens again, using [`heiko_ai::retry::RetryPolicy`] with full jitter
/// and an optional server `retry:` floor.
pub fn backoff(
    failures: u32,
    first: Duration,
    longest: Duration,
    hint: Option<Duration>,
) -> Duration {
    RetryPolicy {
        max_attempts: u32::MAX,
        base: first,
        max_delay: longest,
    }
    .delay_with_hint(failures.max(1), jitter(), hint)
}

/// One frame of a stream, as `parse` reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    /// `{ event, data, id }` for server-sent events, `{ data }` (and
    /// `binary`, its data in base64) for a websocket message.
    pub value: Value,
    /// For server-sent events, the last id the server gave, as
    /// `Last-Event-ID` would send it.
    pub id: Option<String>,
}

/// What reading a stream gave.
#[derive(Debug, Clone, PartialEq)]
pub enum Read {
    Frame(Frame),
    /// A frame longer than [`MAX_FRAME`], dropped.
    TooLarge,
}

/// Thin adapter over [`heiko_ai::sse::SseDecoder`] producing [`Read`] frames
/// for agent triggers.
#[derive(Debug)]
pub struct Sse(SseDecoder);

impl Sse {
    pub fn new(last_id: Option<String>) -> Self {
        Self(SseDecoder::with_limit(last_id, MAX_FRAME))
    }

    pub fn retry(&self) -> Option<Duration> {
        self.0.retry()
    }

    pub fn last_id(&self) -> Option<&str> {
        self.0.last_id()
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Read> {
        self.0
            .push_frames(bytes)
            .into_iter()
            .map(|frame| match frame {
                SseFrame::TooLarge => Read::TooLarge,
                SseFrame::Event(ev) => {
                    let name = ev.event.as_deref().unwrap_or("message");
                    let mut value = json!({ "event": name, "data": ev.data });
                    if let Some(id) = &ev.id {
                        value["id"] = json!(id);
                    }
                    Read::Frame(Frame { value, id: ev.id })
                }
            })
            .collect()
    }
}

/// The byte stream a websocket runs over: TCP, or TLS over it.
trait Io: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// An open stream.
pub struct Connection(Opened);

enum Opened {
    Sse(Box<SseOpen>),
    Websocket(Box<WebSocketStream<Box<dyn Io>>>),
}

struct SseOpen {
    response: reqwest::Response,
    reader: Sse,
    read: VecDeque<Read>,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.0 {
            Opened::Sse(_) => "Connection::Sse",
            Opened::Websocket(_) => "Connection::Websocket",
        })
    }
}

impl Connection {
    /// Opens the stream `kind` names, its headers' secrets from
    /// `secrets`; server-sent events send `last_id` as `Last-Event-ID`.
    /// Errors are not scrubbed: the caller scrubs them.
    pub async fn open(
        kind: &TriggerKind,
        secrets: &BTreeMap<String, String>,
        last_id: Option<String>,
    ) -> Result<Self, String> {
        let TriggerKind::Stream { url, via, headers } = kind else {
            return Err("this trigger is not a stream".into());
        };
        let headers = http::stream_headers(headers.as_ref(), secrets)?;
        let url = reqwest::Url::parse(url)
            .map_err(|error| format!("`{url}` is not a URL: {error}"))?;
        let opened = match via {
            StreamVia::Sse => {
                tokio::time::timeout(
                    OPEN_LIMIT,
                    open_sse(url, headers, last_id),
                )
                .await
            }
            StreamVia::Websocket => {
                tokio::time::timeout(OPEN_LIMIT, open_websocket(url, headers))
                    .await
            }
        };
        opened.map_err(|_| "the stream did not answer in time".to_owned())?
    }

    /// How long the server asked to wait before opening the stream again,
    /// if it did (server-sent events' `retry:`).
    pub fn retry(&self) -> Option<Duration> {
        match &self.0 {
            Opened::Sse(open) => open.reader.retry(),
            Opened::Websocket(_) => None,
        }
    }

    /// What comes next: a frame, one dropped, why the stream failed, or
    /// nothing when it closed.
    pub async fn next(&mut self) -> Option<Result<Read, String>> {
        match &mut self.0 {
            Opened::Sse(open) => loop {
                if let Some(next) = open.read.pop_front() {
                    return Some(Ok(next));
                }
                match open.response.chunk().await {
                    Ok(Some(bytes)) => {
                        let read = open.reader.feed(&bytes);
                        open.read.extend(read);
                    }
                    Ok(None) => return None,
                    Err(error) => return Some(Err(http::error_text(error))),
                }
            },
            Opened::Websocket(socket) => loop {
                let message = match socket.next().await? {
                    Ok(message) => message,
                    Err(error) => {
                        return Some(Err(format!(
                            "the websocket failed: {error}"
                        )));
                    }
                };
                let value = match message {
                    Message::Text(text) => {
                        if text.len() > MAX_FRAME {
                            return Some(Ok(Read::TooLarge));
                        }
                        json!({ "data": text.as_str() })
                    }
                    Message::Binary(bytes) => {
                        if bytes.len() > MAX_FRAME {
                            return Some(Ok(Read::TooLarge));
                        }
                        json!({
                            "data": base64::engine::general_purpose::STANDARD
                                .encode(&bytes),
                            "binary": true,
                        })
                    }
                    Message::Close(_) => return None,
                    // Pings are answered as the socket reads.
                    Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {
                        continue;
                    }
                };
                return Some(Ok(Read::Frame(Frame { value, id: None })));
            },
        }
    }
}

async fn open_sse(
    url: reqwest::Url,
    mut headers: reqwest::header::HeaderMap,
    last_id: Option<String>,
) -> Result<Connection, String> {
    use reqwest::header::{ACCEPT, CACHE_CONTROL, HeaderValue};
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "server-sent events come from an http or https URL, not `{}`",
            url.scheme()
        ));
    }
    headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if let Some(id) = &last_id
        && let Ok(id) = HeaderValue::from_str(id)
    {
        headers.insert("last-event-id", id);
    }
    let response = http::client()
        .get(url)
        .headers(headers)
        .send()
        .await
        .map_err(http::error_text)?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("the stream answered {status}"));
    }
    Ok(Connection(Opened::Sse(Box::new(SseOpen {
        response,
        reader: Sse::new(last_id),
        read: VecDeque::new(),
    }))))
}

async fn open_websocket(
    url: reqwest::Url,
    headers: reqwest::header::HeaderMap,
) -> Result<Connection, String> {
    let secure = match url.scheme() {
        "wss" => true,
        "ws" => false,
        other => {
            return Err(format!(
                "a websocket is a ws or wss URL, not `{other}`"
            ));
        }
    };
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|error| format!("`{url}` cannot open a websocket: {error}"))?;
    for (name, value) in &headers {
        request.headers_mut().insert(name, value.clone());
    }
    let io: Box<dyn Io> = if secure {
        Box::new(
            heiko_ai::http::Tls
                .dial(&url)
                .await
                .map_err(|error| format!("could not connect: {error}"))?,
        )
    } else {
        let host = url.host_str().ok_or("the URL names no host")?;
        let port = url.port_or_known_default().unwrap_or(80);
        Box::new(
            tokio::net::TcpStream::connect((host, port))
                .await
                .map_err(|error| format!("could not connect: {error}"))?,
        )
    };
    let config = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE));
    let (socket, _) =
        tokio_tungstenite::client_async_with_config(request, io, Some(config))
            .await
            .map_err(|error| format!("the websocket did not open: {error}"))?;
    Ok(Connection(Opened::Websocket(Box::new(socket))))
}

#[cfg(test)]
mod tests {
    use hegel::generators::{self as gs, Generator as _};

    use super::*;

    fn frames(reads: Vec<Read>) -> Vec<Value> {
        reads
            .into_iter()
            .map(|read| match read {
                Read::Frame(frame) => frame.value,
                Read::TooLarge => json!("too large"),
            })
            .collect()
    }

    /// One event as a server writes it: maybe a comment, a name, data
    /// lines (with or without the space after `data:`), an id and a
    /// `retry:` field, a number of milliseconds or not, each line ending
    /// in `\n`, `\r\n` or `\r`, then a blank line.
    #[derive(Debug, Clone)]
    struct Written {
        comment: bool,
        name: Option<String>,
        data: Vec<String>,
        spaced: bool,
        id: Option<String>,
        retry: Option<Retry>,
        ends: Vec<&'static str>,
    }

    /// A `retry:` field's value: milliseconds, or what is not.
    #[derive(Debug, Clone)]
    enum Retry {
        Millis(u64),
        Not(&'static str),
    }

    #[hegel::composite]
    fn written(tc: &hegel::TestCase) -> Written {
        let word = |pattern: &str| gs::from_regex(pattern).fullmatch(true);
        Written {
            comment: tc.draw(gs::booleans()),
            name: tc.draw(gs::optional(word("[a-z]{1,5}"))),
            data: tc.draw(gs::vecs(word("[a-zé日]{0,6}")).max_size(3)),
            spaced: tc.draw(gs::booleans()),
            id: tc.draw(gs::optional(word("[a-z0-9]{1,4}"))),
            retry: match tc.draw(gs::integers::<u8>().max_value(2)) {
                0 => None,
                1 => Some(Retry::Millis(
                    tc.draw(gs::integers::<u64>().max_value(9_999)),
                )),
                _ => Some(Retry::Not(tc.draw(gs::sampled_from(vec![
                    "soon", "-1", "", "1.5", "2s",
                ])))),
            },
            ends: tc.draw(
                gs::vecs(gs::sampled_from(vec!["\n", "\r\n", "\r"]))
                    .min_size(8)
                    .max_size(8),
            ),
        }
    }

    /// A stream of events, read in chunks cut anywhere (inside a `\r\n`
    /// or a character included), gives the frames its events say:
    /// each event with data is one frame, named `message` when the server
    /// named none, its data lines joined by newlines, with the last id
    /// given so far, or the one the stream opened with; comments and
    /// events with no data are none. The last id and the last `retry:`
    /// that is a number of milliseconds are the stream's.
    #[hegel::test(test_cases = 300)]
    fn events_come_whole_however_the_stream_is_cut(tc: hegel::TestCase) {
        let events: Vec<Written> =
            tc.draw(gs::vecs(written()).max_size(5).print_as_debug());
        let opened_with: Option<String> = tc.draw(gs::optional(
            gs::from_regex("[a-z0-9]{1,4}").fullmatch(true),
        ));
        let mut bytes = String::new();
        let mut expected = Vec::new();
        let (mut last_id, mut retry) = (opened_with.clone(), None);
        for event in &events {
            let mut lines = Vec::new();
            if event.comment {
                lines.push(": ping".to_owned());
            }
            if let Some(name) = &event.name {
                lines.push(format!("event: {name}"));
            }
            let gap = if event.spaced { " " } else { "" };
            lines.extend(
                event.data.iter().map(|data| format!("data:{gap}{data}")),
            );
            if let Some(id) = &event.id {
                lines.push(format!("id: {id}"));
                last_id = Some(id.clone());
            }
            match &event.retry {
                Some(Retry::Millis(millis)) => {
                    lines.push(format!("retry: {millis}"));
                    retry = Some(Duration::from_millis(*millis));
                }
                Some(Retry::Not(value)) => {
                    tc.event("a retry that is not a number");
                    lines.push(format!("retry: {value}"));
                }
                None => {}
            }
            lines.push(String::new());
            for (line, end) in lines.iter().zip(&event.ends) {
                // A `\n` right after a `\r` ends no other line: a blank
                // line after one ends in `\r\n`.
                let end =
                    if line.is_empty() && *end == "\n" && bytes.ends_with('\r')
                    {
                        "\r\n"
                    } else {
                        end
                    };
                bytes.push_str(line);
                bytes.push_str(end);
            }
            if !event.data.is_empty() {
                let mut frame = json!({
                    "event": event.name.as_deref().unwrap_or("message"),
                    "data": event.data.join("\n"),
                });
                if let Some(id) = &last_id {
                    frame["id"] = json!(id);
                }
                expected.push(frame);
            }
        }
        let bytes = bytes.into_bytes();
        let mut cuts: Vec<usize> = tc.draw(
            gs::vecs(gs::integers::<usize>().max_value(bytes.len()))
                .max_size(6),
        );
        cuts.extend([0, bytes.len()]);
        cuts.sort_unstable();
        cuts.dedup();
        let mut sse = Sse::new(opened_with);
        let mut got = Vec::new();
        for pair in cuts.windows(2) {
            got.extend(frames(sse.feed(&bytes[pair[0]..pair[1]])));
        }
        assert_eq!(got, expected, "{:?}", String::from_utf8_lossy(&bytes));
        assert_eq!(sse.last_id(), last_id.as_deref());
        assert_eq!(sse.retry(), retry);
    }

    #[test]
    fn a_frame_too_long_is_dropped_and_the_next_comes() {
        let mut sse = Sse::new(None);
        let mut long = b"data: ".to_vec();
        long.extend(std::iter::repeat_n(b'x', MAX_FRAME + 10));
        long.extend(b"\n\ndata: next\n\n");
        let got = frames(sse.feed(&long));
        assert_eq!(
            got,
            [
                json!("too large"),
                json!({ "event": "message", "data": "next" })
            ]
        );
        // Many lines that add up past a frame are dropped too.
        let mut many = Vec::new();
        for _ in 0..3 {
            many.extend(b"data: ");
            many.extend(std::iter::repeat_n(b'y', MAX_FRAME / 2));
            many.push(b'\n');
        }
        many.push(b'\n');
        assert_eq!(frames(sse.feed(&many)), [json!("too large")]);
    }
}
