//! The computer's pairing and remote listener contract.

use serde::{Deserialize, Serialize};

pub const NAME: &str = "heiko-phones";
/// The Phones page.
pub const PAGE: &str = "phones";

/// What the Phones page shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhonesData {
    /// "Allow phones": off until the person turns it on.
    pub allowed: bool,
    /// Where a phone could reach this computer.
    pub addresses: Vec<LocalAddress>,
    /// Where heiko listens, once it does: `100.84.12.7:7443`.
    pub listening: Option<String>,
    pub code: Option<ShownCode>,
    pub paired: Vec<Paired>,
    /// Why heiko could not listen, or what last went wrong.
    pub error: Option<String>,
}

/// An address of this computer a phone could reach it at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAddress {
    pub ip: String,
    /// Where it is, in words: `Tailscale`, `wlan0`.
    pub label: String,
}

/// A pairing code on screen, until it expires.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShownCode {
    /// The code as the QR code holds it.
    pub text: String,
    /// Where it reaches the computer.
    pub address: String,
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
        ip: String,
    },
    /// Listen on this IP and port (used by headless `heiko serve`).
    Listen {
        ip: String,
        port: u16,
    },
    /// Return the current [`PhonesData`] snapshot.
    Status,
    ShowCode,
    /// Refuse this phone's token and close its connection.
    Revoke {
        id: String,
    },
}
