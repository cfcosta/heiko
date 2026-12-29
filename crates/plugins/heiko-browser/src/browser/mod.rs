//! Headless Chromium discovery, process lifecycle, and CDP WebSocket transport.

pub mod discover;
pub mod launch;
pub mod transport;

pub use discover::find_browser_binary;
pub use transport::WsCdpClient;
