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
    time::timeout,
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
    #[error("WebSocket upgrade timed out")]
    UpgradeTimeout,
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
    fn into_text(self) -> String {
        match self {
            Self::Json(frame) => frame.to_string(),
            Self::Request(body) => body.to_frame(),
        }
    }
}

/// The driver's handle on a connection task. Dropping it closes the
/// connection.
#[derive(Debug, Clone)]
pub struct ConnectionHandle {
    outgoing: mpsc::Sender<Outgoing>,
    _alive: Arc<oneshot::Sender<()>>,
    pub(super) opened: bool,
}

impl ConnectionHandle {
    /// Queues a frame. Frames queued before the connection opens are sent
    /// once it does, if the handle still lives. Returns false if the
    /// connection is already gone or its bounded queue is full.
    pub fn send(&self, frame: impl Into<Outgoing>) -> bool {
        self.outgoing.try_send(frame.into()).is_ok()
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
                        tokio::select! {
                            biased;
                            _ = cancelled => {
                                let _ = timeout(sockets.limits.close_timeout, socket.close(None)).await;
                            }
                            _ = events.closed() => return,
                            error = pump(&mut socket, connection, frames, &events, sockets.limits) => {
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
                error: None,
            }),
            Ok(Err(_)) => Err(Failure::default()),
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
    mut frames: mpsc::Receiver<Outgoing>,
    events: &mpsc::Sender<ConnectionEvent>,
    limits: SocketLimits,
) -> Option<SocketError> {
    events
        .send(ConnectionEvent::Opened { connection })
        .await
        .ok()?;
    loop {
        tokio::select! {
            outgoing = frames.recv() => {
                let frame = outgoing?;
                if frames.is_closed() { return None; }
                let text = frame.into_text();
                if text.len() > limits.max_request_bytes {
                    return Some(SocketError::RequestTooLarge);
                }
                match timeout(limits.write_timeout, socket.send(Message::text(text))).await {
                    Err(_) => return Some(SocketError::WriteTimeout),
                    Ok(Err(_)) => return None,
                    Ok(Ok(())) => {}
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
            let frame: Value = serde_json::from_str(&text)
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
