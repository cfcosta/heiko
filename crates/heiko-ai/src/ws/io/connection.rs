//! One WebSocket connection as a task: it connects, then passes frames
//! between the socket and the driver until either side closes.
//!
//! Fail closed on corrupt data. Discarding a frame can silently change
//! a streamed argument or turn a truncated response into a success.

use std::{future::Future, io, sync::Arc, time::Duration};

use futures_util::{FutureExt, SinkExt, StreamExt};
use serde_json::Value;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{Semaphore, mpsc, oneshot},
    time::{Instant, timeout},
};
use tokio_tungstenite::{
    WebSocketStream,
    client_async_with_config,
    tungstenite::{self, Message, http, protocol::WebSocketConfig},
};

use crate::{
    chatgpt::{ApiError, ChatGptError},
    refusal::Refusal,
    ws::proto::{continuation::Body, pool::ConnectionId},
};

/// Opens the byte stream a WebSocket runs over, and says how to upgrade
/// it. [`crate::chatgpt::ChatGptConnector`] connects with TLS to OpenAI;
/// tests connect on a simulated network.
pub trait Connector: Send + Sync + 'static {
    type Stream: AsyncRead + AsyncWrite + Unpin + Send + 'static;

    /// Open the byte stream together with the request authenticated
    /// for this dial. A failed sign-in can wrap a [`ChatGptError`] in
    /// [`io::Error`] to preserve the actionable refusal.
    fn connect(
        &self,
    ) -> impl Future<Output = io::Result<(Self::Stream, http::Request<()>)>> + Send;
}

/// A connector can bind a single upgrade to its own credential revision.
/// The revision is a local counter. It is never sent on the wire.
#[derive(Clone, Copy)]
pub(crate) struct UpgradeGeneration(pub u64);

/// Limits for each connection and for the group of sockets dialing together.
#[derive(Debug, Clone, Copy)]
pub struct SocketLimits {
    pub max_connecting: usize,
    pub max_message_bytes: usize,
    pub max_request_bytes: usize,
    pub connect_timeout: Duration,
    pub upgrade_timeout: Duration,
    pub write_timeout: Duration,
    pub close_timeout: Duration,
}

impl Default for SocketLimits {
    fn default() -> Self {
        Self {
            max_connecting: 16,
            max_message_bytes: 16 * 1024 * 1024,
            max_request_bytes: 64 * 1024 * 1024,
            connect_timeout: Duration::from_secs(30),
            upgrade_timeout: Duration::from_secs(15),
            write_timeout: Duration::from_secs(30),
            close_timeout: Duration::from_secs(1),
        }
    }
}

/// Why the connection terminated outside the normal close handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SocketError {
    #[error("WebSocket connection timed out before upgrade")]
    ConnectTimeout,
    #[error("endpoint explicitly refused the WebSocket upgrade")]
    UnsupportedUpgrade { generation: u64 },
    #[error("WebSocket upgrade timed out")]
    UpgradeTimeout,
    #[error("inference deadline exceeded")]
    Deadline,
    #[error("WebSocket request write timed out")]
    WriteTimeout,
    #[error("WebSocket request exceeds its byte limit")]
    RequestTooLarge,
    #[error("WebSocket message exceeds its byte limit")]
    MessageTooLarge,
    #[error("invalid WebSocket inference frame")]
    InvalidFrame,
    #[error("WebSocket request queue is full")]
    QueueFull,
}

/// What a connection task reports to the driver.
#[derive(Debug, Clone, PartialEq)]
pub enum ConnectionEvent {
    /// The connection is open and frames can flow.
    Opened { connection: ConnectionId },
    /// Frames already available in one read, with their wire lengths.
    Frames {
        connection: ConnectionId,
        frames: Vec<(Value, usize)>,
    },
    /// The connection closed or could not open. Always the last event
    /// of a connection, and always sent exactly once. `refusal` says why
    /// it could not open when OpenAI or the sign-in said so: a refused
    /// upgrade (its status, code, request id and body), or a sign-in
    /// that could not give a token.
    Closed {
        connection: ConnectionId,
        refusal: Option<Refusal>,
        retry_after: Option<Duration>,
        error: Option<SocketError>,
    },
}

/// A frame to send.
#[derive(Debug, Clone, PartialEq)]
pub enum Outgoing {
    Json(Value),
    /// A request on the connection's lane. It is serialized by the
    /// connection task, so a full resend costs the driver, which every
    /// lane shares, nothing.
    Request(Body),
}

impl From<Value> for Outgoing {
    fn from(frame: Value) -> Self {
        Self::Json(frame)
    }
}

impl Outgoing {
    fn into_text(self, limit: usize) -> Result<String, SocketError> {
        let bytes = match self {
            Self::Json(frame) => crate::wire_json::encode(&frame, limit),
            Self::Request(body) => crate::wire_json::encode(&body, limit),
        }
        .map_err(|_| SocketError::RequestTooLarge)?;
        Ok(String::from_utf8(bytes).expect("serde_json writes UTF-8"))
    }
}

/// The driver's handle on a connection task. Dropping it closes the
/// connection.
#[derive(Debug, Clone)]
pub struct ConnectionHandle {
    outgoing: mpsc::Sender<(Outgoing, Option<Instant>)>,
    _alive: Arc<oneshot::Sender<()>>,
    pub(super) opened: bool,
}

impl ConnectionHandle {
    /// Queues a frame. Frames queued before the connection opens are sent
    /// once it does, if the handle still lives. Returns false if the
    /// connection is already gone or its bounded queue is full.
    pub fn send(&self, frame: impl Into<Outgoing>) -> bool {
        self.send_until(frame.into(), None)
    }

    pub(super) fn send_until(
        &self,
        frame: Outgoing,
        deadline: Option<Instant>,
    ) -> bool {
        self.outgoing.try_send((frame, deadline)).is_ok()
    }

    pub(super) fn full(&self) -> bool {
        !self.outgoing.is_closed() && self.outgoing.capacity() == 0
    }
}

/// Starts a connection task with the default deadlines and byte limits.
pub fn spawn<C: Connector>(
    connection: ConnectionId,
    connector: Arc<C>,
    events: mpsc::Sender<ConnectionEvent>,
) -> ConnectionHandle {
    Sockets::new(SocketLimits::default()).spawn(connection, connector, events)
}

/// Each transport has a FIFO of dials, separate from its already-open
/// sockets. An abandoned dial returns its place immediately.
#[derive(Clone)]
pub(super) struct Sockets {
    limits: SocketLimits,
    connecting: Arc<Semaphore>,
}

impl Sockets {
    pub(super) fn new(limits: SocketLimits) -> Self {
        Self {
            limits,
            connecting: Arc::new(Semaphore::new(
                limits.max_connecting.clamp(1, Semaphore::MAX_PERMITS),
            )),
        }
    }

    pub(super) fn spawn<C: Connector>(
        &self,
        connection: ConnectionId,
        connector: Arc<C>,
        events: mpsc::Sender<ConnectionEvent>,
    ) -> ConnectionHandle {
        let (outgoing, frames) = mpsc::channel(8);
        let (alive, mut cancelled) = oneshot::channel();
        let sockets = self.clone();
        tokio::spawn(async move {
            let mut failure = Failure::default();
            tokio::select! {
                biased;
                _ = &mut cancelled => {}
                _ = events.closed() => return,
                result = sockets.open(&*connector) => match result {
                    Ok(mut socket) => {
                        let mut writing=false;
                        tokio::select! {
                            biased;
                            _ = cancelled => {
                                // Closing a sink also flushes its write buffer. Do
                                // not finish a cancelled, partially written request.
                                if !writing {
                                    let _ = timeout(sockets.limits.close_timeout, socket.close(None)).await;
                                }
                            }
                            _ = events.closed() => return,
                            error = pump(&mut socket, connection, frames, &events, sockets.limits,&mut writing) => {
                                failure.error = error;
                            }
                        }
                    }
                    Err(why) => failure = why,
                }
            }
            let _ = events
                .send(ConnectionEvent::Closed {
                    connection,
                    refusal: failure.refusal.map(|refusal| *refusal),
                    retry_after: failure.retry_after,
                    error: failure.error,
                })
                .await;
        });
        ConnectionHandle {
            outgoing,
            _alive: Arc::new(alive),
            opened: false,
        }
    }

    async fn open<C: Connector>(
        &self,
        connector: &C,
    ) -> Result<WebSocketStream<C::Stream>, Failure> {
        let limits = self.limits;
        let dial = async {
            let permit = self
                .connecting
                .acquire()
                .await
                .expect("dial gate stays open");
            let result = connector.connect().await;
            (permit, result)
        };
        // Hold the permit through the HTTP upgrade, including token refresh.
        let (_permit, result) = timeout(limits.connect_timeout, dial)
            .await
            .map_err(|_| Failure::from(SocketError::ConnectTimeout))?;
        let (stream, request) = result.map_err(|error| Failure {
            refusal: connect_refusal(&error).map(Box::new),
            ..Failure::default()
        })?;
        let config = WebSocketConfig::default()
            .read_buffer_size(16 * 1024)
            .write_buffer_size(16 * 1024)
            .max_frame_size(Some(limits.max_message_bytes))
            .max_message_size(Some(limits.max_message_bytes));
        let generation =
            request.extensions().get::<UpgradeGeneration>().copied();
        let upgrade = client_async_with_config(request, stream, Some(config));
        match timeout(limits.upgrade_timeout, upgrade).await {
            Err(_) => Err(SocketError::UpgradeTimeout.into()),
            Ok(Ok((socket, _))) => Ok(socket),
            Ok(Err(tungstenite::Error::Http(response))) => Err(Failure {
                retry_after: response
                    .headers()
                    .iter()
                    .filter_map(|(name, value)| {
                        crate::retry::parse_retry_after(
                            name.as_str(),
                            value.to_str().ok()?,
                        )
                    })
                    .max(),
                refusal: Some(Box::new(upgrade_refusal(&response))),
                error: generation
                    .filter(|_| unsupported_upgrade(&response))
                    .map(|UpgradeGeneration(generation)| {
                        SocketError::UnsupportedUpgrade { generation }
                    }),
            }),
            Ok(Err(tungstenite::Error::Io(error))) => Err(Failure {
                refusal: connect_refusal(&error).map(Box::new),
                ..Failure::default()
            }),
            Ok(Err(
                tungstenite::Error::ConnectionClosed
                | tungstenite::Error::Protocol(
                    tungstenite::error::ProtocolError::HandshakeIncomplete,
                ),
            )) => Err(Failure::default()),
            // A dropped connection may be transient. Invalid upgrade
            // headers or a protocol mismatch require intervention. Do not
            // repeat the handshake or expose its contents to the caller.
            Ok(Err(_)) => Err(Failure {
                refusal: Some(Box::new(Refusal::new(
                    crate::retry::Recovery::FixClient,
                    None,
                    None,
                    None,
                    String::new(),
                    "invalid WebSocket upgrade",
                ))),
                ..Failure::default()
            }),
        }
    }
}

#[derive(Default)]
struct Failure {
    refusal: Option<Box<Refusal>>,
    retry_after: Option<Duration>,
    error: Option<SocketError>,
}

impl From<SocketError> for Failure {
    fn from(error: SocketError) -> Self {
        Self {
            error: Some(error),
            ..Self::default()
        }
    }
}

/// The owner can drop the pump at any await point, including a blocked
/// write or a full driver queue. Never enqueue a malformed message.
async fn pump<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    connection: ConnectionId,
    mut frames: mpsc::Receiver<(Outgoing, Option<Instant>)>,
    events: &mpsc::Sender<ConnectionEvent>,
    limits: SocketLimits,
    writing: &mut bool,
) -> Option<SocketError> {
    events
        .send(ConnectionEvent::Opened { connection })
        .await
        .ok()?;
    loop {
        tokio::select! {
            outgoing = frames.recv() => {
                let (frame,deadline) = outgoing?;
                if frames.is_closed() { return None; }
                let text = match frame.into_text(limits.max_request_bytes) {
                    Ok(text)=> text,
                    Err(error)=>return Some(error),
                };
                // Serialization and dialing may consume the remaining time.
                // Check before polling send, even if it would be ready.
                if frames.is_closed(){return None;}
                let (limit,why)=match deadline.map(|at|at.saturating_duration_since(Instant::now())) {
                    Some(left) if left.is_zero()=>return Some(SocketError::Deadline),
                    Some(left) if left<=limits.write_timeout => (left,SocketError::Deadline),
                    _ => (limits.write_timeout,SocketError::WriteTimeout),
                };
                *writing=true;
                match timeout(limit, socket.send(Message::text(text))).await {
                    Err(_) => return Some(why),
                    Ok(Err(_)) => return None,
                    Ok(Ok(())) => *writing=false,
                }
            },
            incoming = socket.next() => {
                let mut batch = Vec::new();
                let mut total = 0;
                let mut next = incoming;
                let end = loop {
                    match decode(next) {
                        Ok(Some((frame, bytes))) => {
                            total += bytes;
                            batch.push((frame, bytes));
                        }
                        // Yield on a ping so tungstenite can send its reply.
                        Ok(None) => break None,
                        Err(error) => break Some(error),
                    }
                    // Never wait on the network to fill a batch. A busy
                    // socket gives pending writes and cancellation a turn.
                    if total >= 64 * 1024 || batch.len() == 8 {
                        break None;
                    }
                    let Some(ready) = socket.next().now_or_never() else { break None };
                    next = ready;
                };
                if !batch.is_empty() {
                    events.send(ConnectionEvent::Frames { connection, frames: batch }).await.ok()?;
                }
                if let Some(error) = end {
                    return error;
                }
            }
        }
    }
}

/// Preserve valid messages that preceded a close or framing error.
fn decode(
    message: Option<tungstenite::Result<Message>>,
) -> Result<Option<(Value, usize)>, Option<SocketError>> {
    match message {
        Some(Ok(Message::Text(text))) => {
            let frame = crate::wire_json::parse(&text)
                .map_err(|_| Some(SocketError::InvalidFrame))?;
            if !frame.get("type").is_some_and(Value::is_string) {
                return Err(Some(SocketError::InvalidFrame));
            }
            Ok(Some((frame, text.len())))
        }
        Some(Ok(Message::Binary(_)) | Err(tungstenite::Error::Utf8(_))) => {
            Err(Some(SocketError::InvalidFrame))
        }
        Some(Err(tungstenite::Error::Capacity(_))) => {
            Err(Some(SocketError::MessageTooLarge))
        }
        Some(Ok(Message::Close(_))) | None | Some(Err(_)) => Err(None),
        Some(Ok(_)) => Ok(None),
    }
}

/// A connect failure the sign-in explained; `None` for a plain network
/// failure.
fn connect_refusal(error: &io::Error) -> Option<Refusal> {
    if let Some(chatgpt) = error
        .get_ref()
        .and_then(|e| e.downcast_ref::<ChatGptError>())
    {
        return Refusal::from_chatgpt(chatgpt);
    }
    let recovery = crate::retry::connect_recovery(error.kind());
    (recovery == crate::retry::Recovery::FixClient).then(|| {
        Refusal::new(
            recovery,
            None,
            None,
            None,
            String::new(),
            format!(
                "WebSocket connection rejected before upgrade ({})",
                error.kind()
            ),
        )
    })
}

/// Only the opening handshake can establish that an upgrade is unsupported.
/// Tungstenite returns just the bytes read with the headers, so an absent
/// body alone cannot exclude a delayed API error. Require an explicit zero
/// length, no competing recovery instructions and a positive indication.
fn unsupported_upgrade(response: &http::Response<Option<Vec<u8>>>) -> bool {
    let headers = response.headers();
    let single = |name: &str| {
        let mut values = headers.get_all(name).iter();
        let value = values.next()?.to_str().ok()?;
        values.next().is_none().then_some(value)
    };
    if single("content-length") != Some("0")
        || response
            .body()
            .as_ref()
            .is_some_and(|bytes| !bytes.is_empty())
        || [
            "transfer-encoding",
            "location",
            "retry-after",
            "retry-after-ms",
            "www-authenticate",
            "proxy-authenticate",
        ]
        .iter()
        .any(|name| headers.contains_key(*name))
    {
        return false;
    }

    match response.status() {
        // RFC 9110 §15.5.6. The endpoint explicitly allows a POST but
        // rejects the GET needed to open the socket.
        http::StatusCode::METHOD_NOT_ALLOWED => {
            let Some(methods) = single("allow") else {
                return false;
            };
            methods.split(',').map(str::trim).any(|s| s == "POST")
                && methods
                    .split(',')
                    .map(str::trim)
                    .all(|s| matches!(s, "POST" | "OPTIONS" | "HEAD"))
        }
        // RFC 6455 §4.2.2. A plain 426 can require a different protocol,
        // so only accept an explicit list excluding our version (13).
        http::StatusCode::UPGRADE_REQUIRED => {
            single("upgrade")
                .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
                && single("sec-websocket-version").is_some_and(|versions| {
                    versions.split(',').map(str::trim).all(|version| {
                        version
                            .parse::<u8>()
                            .is_ok_and(|v| v != 13 && v.to_string() == version)
                    })
                })
        }
        _ => false,
    }
}

/// The refusal of an upgrade answered with an HTTP status instead of 101.
fn upgrade_refusal(response: &http::Response<Option<Vec<u8>>>) -> Refusal {
    let request_id = response
        .headers()
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let body = response.body().as_deref().unwrap_or_default();
    Refusal::from_api(&ApiError::new(
        response.status().as_u16(),
        request_id,
        body,
    ))
}

#[cfg(test)]
mod tests;
