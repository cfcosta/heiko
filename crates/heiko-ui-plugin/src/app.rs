//! The computer's window as phones mirror it (ADR 0046): what it
//! applies goes out, a phone that needs everything is sent what it
//! shows, and what a phone sends the window acts on as on its own. The
//! kernel keeps what crosses and what a phone may ask; a plugin that
//! carries it to phones (heiko-phones) reaches the window only through
//! this, the service [`crate::services::names::APP`].

use std::sync::Arc;

pub use heiko_ui_client::remote::{
    ClientRequest,
    ClientStatus,
    ClientStatusReply,
};

/// One pre-encoded binary CBOR body for phones: what the window applied, or
/// an answer to a phone's request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feed {
    pub body: Vec<u8>,
    /// An answer, which a phone that missed it asks again: sent to the
    /// phones there now, unnumbered and not kept.
    pub transient: bool,
    /// When `Some(device)`, deliver only to that specific device instead
    /// of broadcasting to every connected phone.
    pub target: Option<String>,
}

/// Where the window sends what phones are sent, on its own thread, in
/// the order it applies it.
pub type Sink = Arc<dyn Fn(Feed) + Send + Sync>;

/// Hands a phone that needs everything what the window shows, as of the
/// last body sent to the sink.
pub type Reply = Box<dyn FnOnce(Vec<Vec<u8>>) + Send>;

/// Returns the canonical CBOR-encoded executed-intent frontier (`DotContext`)
/// durably recorded for `device`, or `None` if unavailable.
pub type ExecutedLookup = Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;

/// Confirms whether a phone's durable request became recoverable on the host
/// (`true`) or failed before becoming durable (`false`).
///
/// Dropping a [`Commit`] without calling [`Commit::confirm`] or
/// [`Commit::reject`] automatically rejects the request, ensuring the host
/// never acknowledges an edit whose durability was not confirmed.
pub struct Commit {
    send: Option<Box<dyn FnOnce(bool) + Send>>,
}

impl std::fmt::Debug for Commit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Commit")
            .field("pending", &self.send.is_some())
            .finish()
    }
}

impl Commit {
    /// Creates a durable-commit callback.
    pub fn new(send: impl FnOnce(bool) + Send + 'static) -> Self {
        Self {
            send: Some(Box::new(send)),
        }
    }

    /// A no-op commit handle for ephemeral RPCs or tests that do not need
    /// transport acknowledgement.
    pub fn noop() -> Self {
        Self { send: None }
    }

    /// Confirms that the phone's request is now durably recoverable on the
    /// host.
    pub fn confirm(mut self) {
        if let Some(send) = self.send.take() {
            send(true);
        }
    }

    /// Rejects the phone's request because the host could not make it durable.
    pub fn reject(mut self) {
        if let Some(send) = self.send.take() {
            send(false);
        }
    }
}

impl Drop for Commit {
    fn drop(&mut self) {
        if let Some(send) = self.send.take() {
            send(false);
        }
    }
}

/// What came of what a phone sent ([`App::up`]).
#[derive(Debug)]
pub enum Up {
    /// The window takes it (and owns its [`Commit`] handle), or it was not
    /// something a phone may ask.
    Taken,
    /// The phone gave its name, which is the carrier's to persist before
    /// confirming `commit`.
    Renamed { name: String, commit: Commit },
}

/// The computer's window, as a plugin that carries it to phones sees it.
pub trait App: Send + Sync {
    /// Sends what the window applies, and its answers to phones, to
    /// `sink` from now on; `None` stops, and forgets what phones asked.
    fn mirror(&self, sink: Option<Sink>);

    /// Registers a lookup returning each paired device's durably persisted
    /// executed-intent frontier (canonical CBOR `DotContext`) so periodic
    /// heartbeats advertise that device's actual acknowledgement digest.
    fn set_executed_lookup(&self, _lookup: Option<ExecutedLookup>) {}

    /// Hands `reply` what the window shows, on the window's thread, so
    /// that nothing sent to the sink falls between them.
    fn snapshot(&self, reply: Reply);

    /// What the phone `device` sent (raw binary CBOR bytes), together with a
    /// [`Commit`] handle that must be confirmed only once the change is
    /// durably recoverable on the host.
    fn up(&self, device: &str, body: Vec<u8>, commit: Commit) -> Up;

    /// The phone `device` left: nothing is built for it any more.
    fn left(&self, device: &str);
}
