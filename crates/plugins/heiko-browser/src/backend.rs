//! Shared traits and data types between the CDP protocol layer, headless
//! Chromium launcher/transport, and Luau tool layer.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A browser target (tab/page) returned by CDP `Target.getTargets`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetInfo {
    pub id: String,
    pub target_type: String,
    pub title: String,
    pub url: String,
}

/// A captured page screenshot with viewport metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Screenshot {
    pub png_base64: String,
    pub width: u32,
    pub height: u32,
    pub dpr: f64,
}

/// Low-level CDP session interface implemented by the WebSocket transport
/// and mocked in unit tests.
#[async_trait]
pub trait CdpClient: Send + Sync + 'static {
    /// Sends a CDP command (`method` + `params`), optionally scoped to a
    /// flat-attached target `session_id`, and returns its `result` JSON object.
    async fn send(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
    ) -> anyhow::Result<Value>;

    /// Lists open page targets.
    async fn list_targets(&self) -> anyhow::Result<Vec<TargetInfo>>;

    /// Attaches to `target_id` (using flat session mode) and returns its
    /// CDP `sessionId`. Reuses an existing attachment when already attached.
    async fn attach_target(&self, target_id: &str) -> anyhow::Result<String>;

    /// Closes the underlying CDP connection (and tears down any managed
    /// headless Chromium process).
    async fn close(&self) -> anyhow::Result<()>;
}
