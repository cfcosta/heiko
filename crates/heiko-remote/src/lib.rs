//! heiko on a phone connects to a heiko running on a computer (decision
//! 0013, 0072). This crate carries what crosses between the two, with no
//! UI toolkit in it:
//!
//! - [`clock`]: the time both sides go by, which tests set;
//! - [`pairing`]: the code the computer shows as a QR code;
//! - [`tls`]: the computer's self-signed certificate, trusted by its
//!   fingerprint;
//! - [`devices`]: the phones paired with the computer, their tokens, and
//!   the host's durable executed-intent log;
//! - [`wire`]: canonical binary CBOR frames on the socket (protocol v4);
//! - [`feed`]: the numbered messages, scoped per host run, kept so a phone
//!   that comes back gets what it missed, with no sockets in it;
//! - [`outbox`]: the phone's durable requests and stable replica identity,
//!   sent again until the computer took them, and taken once;
//! - [`server`]: the computer's side: pairing, tokens, and messages
//!   numbered so a phone that comes back gets what it missed;
//! - [`client`]: the phone's side.

pub mod client;
pub mod clock;
pub mod devices;
pub mod feed;
pub mod outbox;
pub mod pairing;
pub mod reach;
pub mod server;
pub mod server_core;
pub mod tls;
pub mod wire;

pub use client::{ClientError, Connection, Credentials, Sender};
pub use clock::{Clock, SystemClock};
pub use devices::Device;
pub use heiko_crdt::dot::{Dot, DotContext, ReplicaId};
pub use pairing::{
    Address,
    Fingerprint,
    PairingCode,
    PairingSecret,
    ParseError,
};
pub use reach::reach;
pub use server::{ConnId, Server, ServerConfig, ServerEvent, ServerHandle};
pub use server_core::{
    ClientReplyError,
    ClientReplyTarget,
    CommitUpDecision,
    HelloDecision,
    PendingCommit,
    PendingHello,
    ServerAction,
    ServerCore,
};
pub use wire::{Down, FeedCursor, Payload, Refusal, Up};

/// Fills `bytes` from the system's random source.
fn random(bytes: &mut [u8]) {
    getrandom::fill(bytes).expect("the system has a random source");
}
