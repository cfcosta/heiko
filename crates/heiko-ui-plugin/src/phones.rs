//! The computer's pairing and remote listener contract.

use std::net::{IpAddr, SocketAddr};

use serde::{Deserialize, Serialize};

pub const NAME: &str = "heiko-phones";
/// The Phones page.
pub const PAGE: &str = "phones";

/// What others may know of the paired phones.
pub trait PairedPhones: Send + Sync {
    fn count(&self) -> usize;
}

/// What the Phones page shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhonesData {
    pub addresses: Vec<LocalAddress>,
    #[serde(flatten)]
    pub listener: Listener,
}

/// A code and a device list only exist for a bound listener.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Listener<T = Serving> {
    #[default]
    Off,
    Starting,
    Failed {
        error: String,
    },
    Listening(Box<T>),
}

impl<T> Listener<T> {
    pub fn allowed(&self) -> bool {
        !matches!(self, Self::Off)
    }
    pub fn bound(&self) -> Option<&T> {
        match self {
            Self::Listening(bound) => Some(bound.as_ref()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Serving {
    pub code: ShownCode,
    pub paired: Vec<Paired>,
}

/// An address of this computer a phone could reach it at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAddress {
    pub ip: IpAddr,
    /// Where it is, in words: `Tailscale`, `wlan0`.
    pub label: String,
}

/// A pairing code on screen, until it expires.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShownCode {
    /// The code as the QR code holds it.
    pub text: String,
    /// Where it reaches the computer.
    pub address: SocketAddr,
    pub secret: String,
    /// The certificate's fingerprint, short.
    pub certificate: String,
    /// The whole fingerprint, in lines, for a phone that types the
    /// address to compare with.
    pub lines: Vec<String>,
    /// When it stops working, in milliseconds since 1970.
    pub expires: i64,
}

impl std::fmt::Debug for ShownCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShownCode")
            .field("address", &self.address)
            .field("expires", &self.expires)
            .finish_non_exhaustive()
    }
}

/// A paired phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paired {
    pub id: String,
    pub name: String,
    /// When it paired: `2026-09-30T12:03:11Z`.
    pub paired_at: String,
    pub last_seen: Option<String>,
}

/// What the person asked of the Phones page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "kebab-case")]
pub enum Act {
    Allow {
        allow: bool,
    },
    /// Listen on this IP.
    ListenOn {
        ip: IpAddr,
    },
    /// Start a headless listener for this invocation. Reply with [Serving].
    Serve {
        listen: Option<SocketAddr>,
    },
    ShowCode,
    /// Refuse this phone's token and close its connection.
    Revoke {
        id: String,
    },
}
