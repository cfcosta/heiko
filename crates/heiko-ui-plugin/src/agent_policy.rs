//! The `heiko.agent-policy` slot and service (ADR 0070): pure orchestration
//! policy for coalescing, retries,
//! event batch formatting, and agent-to-agent ping-pong hop guards.
//!
//! Enforced fail-closed: if no active plugin fills `heiko.agent-policy` or a
//! policy hook errors, callers must refuse delivery rather than bypassing
//! daily token caps or hop limits.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{registry::HostFuture, slots::Slot};

/// The slot.
pub const AGENT_POLICY: Slot<dyn AgentPolicy> = Slot::new("heiko.agent-policy");

/// A nonempty queue whose owner has not paused, exceeded the budget or
/// started another turn. No credentials or counters cross this boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryInput {
    pub now: i64,
    pub oldest: i64,
    pub window_secs: u64,
}

/// Only an attempted send can need a retry delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DeliveryDecision {
    Wait {},
    Send { retry_secs: std::num::NonZeroU32 },
}

/// One event passed to `agent_policy.format_batch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchEvent {
    pub trigger: String,
    pub kind: String,
    pub id: String,
    pub at: i64,
    pub data: Value,
}

/// Inputs to `agent_policy.format_batch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchInput {
    pub events: Vec<BatchEvent>,
    pub utc_offset: i32,
}

/// Output of `agent_policy.format_batch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormattedBatch {
    pub message: String,
    pub heard: String,
}

/// Output of `agent_policy.hops_of`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HopCheck {
    pub next_hops: u64,
    pub max_hops: u64,
}

/// Pure orchestration policy for autonomous agents (`heiko.agent-policy`).
pub trait AgentPolicy: Send + Sync {
    /// Choose whether an eligible batch has waited long enough.
    fn decide_delivery<'a>(
        &'a self,
        input: DeliveryInput,
    ) -> HostFuture<'a, Result<DeliveryDecision, String>>;

    /// Formats a batch of events into the agent turn message and one-line
    /// `heard` summary.
    fn format_batch<'a>(
        &'a self,
        input: BatchInput,
    ) -> HostFuture<'a, Result<FormattedBatch, String>>;

    /// Computes the hop count for an agent-to-agent message sent from a turn
    /// that heard `input`, along with the maximum allowed hops.
    fn hops_of<'a>(
        &'a self,
        input: &'a str,
    ) -> HostFuture<'a, Result<HopCheck, String>>;
}
#[cfg(test)]
mod tests {
    use serde_json::{from_value, json};

    use super::DeliveryDecision;

    #[test]
    fn only_a_send_defines_a_positive_retry_delay() {
        for bad in [
            json!({"kind":"wait","retry_secs":30}),
            json!({"kind":"send"}),
            json!({"kind":"send","retry_secs":0}),
            json!({"kind":"send","retry_secs":-1}),
            json!({"kind":"send","retry_secs":30,"paused":false}),
        ] {
            assert!(
                from_value::<DeliveryDecision>(bad.clone()).is_err(),
                "{bad}"
            );
        }
    }
}
