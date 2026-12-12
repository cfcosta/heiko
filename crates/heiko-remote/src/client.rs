//! The phone's side: read a computer's certificate, pair with it, and
//! connect again with the device token over canonical binary CBOR frames
//! (protocol v4, ADR 0072).

use std::{fmt, io, time::Duration};

use futures_util::{
    SinkExt as _,
    StreamExt as _,
    stream::{SplitSink, SplitStream},
};
use heiko_crdt::{
    canonical::CanonicalError,
    dot::{DotContext, ReplicaId},
};
use serde::{Deserialize, Serialize};
use tokio::{
    net::TcpStream,
    sync::mpsc::{self, UnboundedSender},
    time::timeout,
};
use tokio_rustls::{
    TlsConnector,
    client::TlsStream,
    rustls::pki_types::ServerName,
};
use tokio_tungstenite::{
    WebSocketStream,
    client_async_with_config,
    tungstenite::{self, Message},
};

use crate::{
    pairing::{Address, Fingerprint, PairingSecret},
    tls::{Pinned, SERVER_NAME},
    wire::{
        self,
        Answer,
        Capabilities,
        ChunkReassembler,
        ClientServices,
        Down,
        FeedCursor,
        Hello,
        Refusal,
        Up,
        VERSION,
        ws_config,
    },
};

/// How long reaching a computer may take.
const CONNECT: Duration = Duration::from_secs(5);
/// A host that sends nothing for this long, not even a ping, is gone.
const IDLE: Duration = Duration::from_secs(45);

type Socket = WebSocketStream<TlsStream<TcpStream>>;

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("could not reach {address}: {source}")]
    Unreachable { address: Address, source: io::Error },
    #[error("{address} did not answer in time")]
    Timeout { address: Address },
    #[error("the computer's certificate is not the one expected ({})", found.short())]
    CertificateMismatch { found: Fingerprint },
    #[error("refused: {0}")]
    Refused(#[from] Refusal),
    #[error(transparent)]
    WebSocket(#[from] tungstenite::Error),
    #[error("a frame is not valid: {0}")]
    Cbor(#[from] CanonicalError),
    #[error("the computer answered out of turn: {0}")]
    Protocol(&'static str),
    #[error("the connection is closed")]
    Closed,
}

impl ClientError {
    /// Whether trying again later may work: the computer was not there,
    /// rather than saying no.
    pub fn is_unreachable(&self) -> bool {
        matches!(
            self,
            Self::Unreachable { .. }
                | Self::Timeout { .. }
                | Self::WebSocket(_)
                | Self::Closed
        )
    }
}

const CREDENTIALS_FORMAT_VERSION: u32 = 1;

fn credentials_format_version() -> u32 {
    CREDENTIALS_FORMAT_VERSION
}

/// What a phone keeps to connect again (revocable authentication state,
/// persisted separately from the phone's stable [`ReplicaId`] and outbox).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credentials {
    #[serde(default = "credentials_format_version")]
    pub version: u32,
    /// The computer's stable replica identity.
    pub host_id: ReplicaId,
    /// The computer's name.
    pub host: String,
    pub address: Address,
    pub fingerprint: Fingerprint,
    /// This phone's device id (rotated on each pairing).
    pub device: String,
    pub token: String,
}

/// Never prints the token.
impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("host_id", &self.host_id)
            .field("host", &self.host)
            .field("address", &self.address)
            .field("device", &self.device)
            .finish_non_exhaustive()
    }
}

/// Reads the certificate of whatever answers at `address`, trusting
/// nothing: for a person to compare with the computer's.
pub async fn probe(address: &Address) -> Result<Fingerprint, ClientError> {
    let pinned = Pinned::recording();
    tls(address, &pinned).await?;
    pinned.seen().ok_or(ClientError::Protocol("no certificate"))
}

/// Pairs with the computer at `address`, whose certificate must be
/// `fingerprint`, trading `secret` for a device token while binding this
/// phone's stable `replica` identity.
pub async fn pair(
    address: &Address,
    fingerprint: Fingerprint,
    secret: &PairingSecret,
    name: &str,
    replica: ReplicaId,
) -> Result<(Connection, Credentials), ClientError> {
    let hello = Hello::Pair {
        version: VERSION,
        capabilities: Capabilities::offer(),
        replica,
        secret: secret.to_string(),
        name: name.to_owned(),
    };
    let (connection, token) = open(address, fingerprint, &hello).await?;
    let token = token.ok_or(ClientError::Protocol("paired without a token"))?;
    let credentials = Credentials {
        version: CREDENTIALS_FORMAT_VERSION,
        host_id: connection.host_id,
        host: connection.host.clone(),
        address: address.clone(),
        fingerprint,
        device: connection.device.clone(),
        token,
    };
    Ok((connection, credentials))
}

/// Connects again as a paired phone with its stable `replica`. With the
/// [`FeedCursor`] of the last message it had, the computer sends what it
/// missed if it is still the same feed run and still has it.
pub async fn resume(
    credentials: &Credentials,
    replica: ReplicaId,
    last: Option<FeedCursor>,
) -> Result<Connection, ClientError> {
    let hello = Hello::Resume {
        version: VERSION,
        capabilities: Capabilities::offer(),
        replica,
        token: credentials.token.clone(),
        last,
    };
    let (connection, _) =
        open(&credentials.address, credentials.fingerprint, &hello).await?;
    Ok(connection)
}

async fn tls(
    address: &Address,
    pinned: &std::sync::Arc<Pinned>,
) -> Result<TlsStream<TcpStream>, ClientError> {
    let timed_out = || ClientError::Timeout {
        address: address.clone(),
    };
    let unreachable = |source| ClientError::Unreachable {
        address: address.clone(),
        source,
    };
    let tcp = timeout(
        CONNECT,
        TcpStream::connect((address.host.as_str(), address.port)),
    )
    .await
    .map_err(|_| timed_out())?
    .map_err(unreachable)?;
    let _ = tcp.set_nodelay(true);
    let name = ServerName::try_from(SERVER_NAME).expect("a valid DNS name");
    let connector = TlsConnector::from(pinned.client_config());
    match timeout(CONNECT, connector.connect(name, tcp)).await {
        Err(_) => Err(timed_out()),
        Ok(Ok(stream)) => Ok(stream),
        Ok(Err(error)) => match (pinned.seen(), pinned.expected()) {
            (Some(found), Some(expected)) if found != expected => {
                Err(ClientError::CertificateMismatch { found })
            }
            _ => Err(unreachable(error)),
        },
    }
}

async fn open(
    address: &Address,
    fingerprint: Fingerprint,
    hello: &Hello,
) -> Result<(Connection, Option<String>), ClientError> {
    timeout(CONNECT, open_inner(address, fingerprint, hello))
        .await
        .map_err(|_| ClientError::Timeout {
            address: address.clone(),
        })?
}

async fn open_inner(
    address: &Address,
    fingerprint: Fingerprint,
    hello: &Hello,
) -> Result<(Connection, Option<String>), ClientError> {
    let stream = tls(address, &Pinned::expecting(fingerprint)).await?;
    let (socket, _) = client_async_with_config(
        format!("wss://{SERVER_NAME}/"),
        stream,
        Some(ws_config()),
    )
    .await?;
    let (mut sink, mut stream) = socket.split();
    sink.send(Message::Binary(wire::encode(hello)?.into()))
        .await?;
    let answer = loop {
        match stream.next().await {
            Some(Ok(Message::Binary(bytes))) => {
                break wire::decode::<Answer>(&bytes)?;
            }
            Some(Ok(Message::Close(_))) | None => {
                return Err(ClientError::Closed);
            }
            Some(Err(error)) => return Err(error.into()),
            Some(Ok(_)) => {}
        }
    };
    let (
        host_id,
        host,
        device,
        token,
        feed,
        resumed,
        executed,
        client_services,
    ) = match answer {
        Answer::Refused { reason } => return Err(reason.into()),
        Answer::Welcome {
            version,
            capabilities,
            host_id,
            host,
            device,
            token,
            feed,
            resumed,
            executed,
        } => {
            if version != VERSION {
                return Err(ClientError::Refused(Refusal::Version {
                    speaks: version,
                }));
            }
            let client_services =
                hello.capabilities().common_services(&capabilities);
            (
                host_id,
                host,
                device,
                token,
                feed,
                resumed,
                executed,
                client_services,
            )
        }
    };
    let (sender, outgoing) = mpsc::unbounded_channel();
    tokio::spawn(write(sink, outgoing));
    let connection = Connection {
        address: address.clone(),
        stream,
        sender: Sender { sender },
        reassembler: ChunkReassembler::default(),
        host_id,
        host,
        device,
        feed,
        resumed,
        executed,
        client_services,
    };
    Ok((connection, token))
}

const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// Sends what the app gives it, until the app or the socket closes.
async fn write(
    mut sink: SplitSink<Socket, Message>,
    mut outgoing: mpsc::UnboundedReceiver<Up>,
) {
    while let Some(up) = outgoing.recv().await {
        let frame = match wire::encode(&up) {
            Ok(frame) => frame,
            Err(error) => {
                eprintln!("heiko-remote: failed to encode Up frame: {error}");
                return;
            }
        };
        if !matches!(
            timeout(WRITE_TIMEOUT, sink.send(Message::Binary(frame.into())))
                .await,
            Ok(Ok(()))
        ) {
            return;
        }
    }
    let _ = timeout(WRITE_TIMEOUT, sink.send(Message::Close(None))).await;
}

/// A connection to a computer.
pub struct Connection {
    address: Address,
    stream: SplitStream<Socket>,
    sender: Sender,
    reassembler: ChunkReassembler,
    host_id: ReplicaId,
    host: String,
    device: String,
    feed: ReplicaId,
    resumed: bool,
    executed: DotContext,
    client_services: Option<ClientServices>,
}

impl Connection {
    pub fn client_services(&self) -> Option<ClientServices> {
        self.client_services
    }

    /// The next message from the computer; None once it closed.
    ///
    /// Multi-frame [`Down::Chunk`] transfers are reassembled transparently
    /// before returning the complete [`Down`] frame. If the socket closes
    /// mid-transfer, returns `Err(ClientError::Closed)` so the caller retries
    /// cleanly without advancing its cursor.
    pub async fn recv(&mut self) -> Result<Option<Down>, ClientError> {
        loop {
            let frame =
                timeout(IDLE, self.stream.next()).await.map_err(|_| {
                    ClientError::Timeout {
                        address: self.address.clone(),
                    }
                })?;
            match frame {
                Some(Ok(Message::Binary(bytes))) => {
                    let down: Down = wire::decode(&bytes)?;
                    match self
                        .reassembler
                        .push(down)
                        .map_err(ClientError::Protocol)?
                    {
                        Some(complete) => {
                            if let Down::ClientReply { body, .. } = &complete
                                && (self.client_services.is_none()
                                    || body.len() > wire::MAX_CLIENT_REPLY)
                            {
                                return Err(ClientError::Protocol(
                                    "private reply is unsupported or too large",
                                ));
                            }
                            return Ok(Some(complete));
                        }
                        None => continue,
                    }
                }
                Some(Ok(Message::Close(_))) | None => {
                    if self.reassembler.has_in_flight() {
                        return Err(ClientError::Closed);
                    }
                    return Ok(None);
                }
                Some(Err(error)) => return Err(error.into()),
                // Pings are answered as they are read.
                Some(Ok(_)) => {}
            }
        }
    }

    pub fn sender(&self) -> Sender {
        self.sender.clone()
    }

    /// The computer's stable replica identity.
    pub fn host_id(&self) -> ReplicaId {
        self.host_id
    }

    /// The computer's name.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// This phone's device id.
    pub fn device(&self) -> &str {
        &self.device
    }

    /// The current host boot's feed id.
    pub fn feed(&self) -> ReplicaId {
        self.feed
    }

    /// Builds a [`FeedCursor`] for `seq` on this connection's feed.
    pub fn cursor(&self, seq: u64) -> FeedCursor {
        FeedCursor {
            feed: self.feed,
            seq,
        }
    }

    /// Whether the computer sends what the phone missed, rather than a
    /// snapshot.
    pub fn resumed(&self) -> bool {
        self.resumed
    }

    /// Intent dots of this phone's replica already executed by the host.
    pub fn executed(&self) -> &DotContext {
        &self.executed
    }
}

/// Sends to the computer; clones send on the same connection.
#[derive(Clone)]
pub struct Sender {
    sender: UnboundedSender<Up>,
}

impl Sender {
    /// Sends a request from the phone's [`Outbox`](crate::outbox::Outbox).
    pub fn send(&self, up: Up) -> Result<(), ClientError> {
        if self.sender.send(up).is_err() {
            return Err(ClientError::Closed);
        }
        Ok(())
    }
}

#[cfg(test)]
mod private_reply_tests;
