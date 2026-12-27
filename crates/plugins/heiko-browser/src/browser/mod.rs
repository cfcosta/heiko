//! Headless Chromium discovery, process lifecycle, and CDP WebSocket transport.

pub mod discover;
pub mod launch;
pub mod transport;

pub use discover::find_browser_binary;
pub use launch::{
    LaunchConfig,
    LaunchedBrowser,
    fetch_ws_url_from_port,
    parse_devtools_ws_url,
};
pub use transport::WsCdpClient;
