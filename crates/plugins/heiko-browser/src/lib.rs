//! Headless Chromium browser automation over Chrome DevTools Protocol (CDP),
//! exposed to agents as Luau `browser.*` tools in `heiko-codemode`.
//!
//! Without the `host` feature, only the UI half ([`BrowserUi`], [`Settings`],
//! [`Record`], [`Act`]) compiles so clients do not link WebSocket or process
//! dependencies (ADR 0030).

#[cfg(feature = "host")]
pub mod backend;
#[cfg(feature = "host")]
pub mod browser;
#[cfg(feature = "host")]
pub mod cdp;
#[cfg(feature = "host")]
pub mod decide_ops;
#[cfg(feature = "host")]
mod half;
#[cfg(feature = "host")]
pub mod ops;
#[cfg(feature = "host")]
pub mod plugin;
#[cfg(feature = "host")]
pub mod tools;
pub mod ui;

#[cfg(feature = "host")]
pub use half::BrowserHost;
use serde::{Deserialize, Serialize};
pub use ui::BrowserUi;

/// The plugin's name, for both its halves.
pub const NAME: &str = "heiko-browser";

/// Persisted settings for `heiko-browser`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Optional explicit path to a Chromium-based browser binary.
    /// When `None`, `HEIKO_BROWSER_BIN` and `PATH` are searched.
    pub binary: Option<String>,
    /// Optional local CDP debugging port to attach to instead of launching
    /// a managed headless Chromium instance.
    pub debug_port: Option<u16>,
}

/// The browser stores instruction digests and lifecycle events together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Publication {
    Context {
        digest: Option<String>,
    },
    #[serde(untagged)]
    Status(Record),
}

/// A change in the browser's status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Record {
    Launched { port: u16 },
    Connected { port: u16 },
    Closed,
    Failed { message: String },
}

/// Actions sent from `BrowserUi` to `BrowserHost`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "snake_case")]
pub enum Act {
    SetBinary { binary: Option<String> },
    SetDebugPort { port: Option<u16> },
}
