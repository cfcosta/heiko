//! The `heiko.agent-policy` slot and service (ADR 0070): pure orchestration
//! policy for coalescing, retries, daily caps,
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

/// Inputs to `agent_policy.decide_delivery`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct DeliveryInput {
    #[n(0)]
    pub now: i64,
    #[n(1)]
    pub day: String,
    #[n(2)]
    pub paused: bool,
    #[n(3)]
    pub running: bool,
    #[n(4)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<i64>,
    #[n(5)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_oldest: Option<i64>,
    #[n(6)]
    pub queue_len: usize,
    #[n(7)]
    pub used_today: u64,
    #[n(8)]
    pub daily_cap: u64,
    #[n(9)]
    pub extra_today: u64,
    #[n(10)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_day: Option<String>,
    #[n(11)]
    pub window_secs: u64,
}

/// Output of `agent_policy.decide_delivery`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct DeliveryDecision {
    /// Whether queued events should be delivered to a turn right now.
    #[n(0)]
    pub deliver: bool,
    /// One of `"waiting"`, `"working"`, `"paused"`, `"at_cap"`.
    #[n(1)]
    pub status: String,
    /// Effective daily token cap for `day`.
    #[n(2)]
    pub cap_today: u64,
    /// Seconds to wait before retrying after a failed turn start.
    #[n(3)]
    pub retry_secs: i64,
}

/// One event passed to `agent_policy.format_batch`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct BatchEvent {
    #[n(0)]
    pub trigger: String,
    #[n(1)]
    pub kind: String,
    #[n(2)]
    pub id: String,
    #[n(3)]
    pub at: i64,
    #[cbor(n(4), with = "heiko_cbor_json")]
    pub data: Value,
}

/// Inputs to `agent_policy.format_batch`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct BatchInput {
    #[n(0)]
    pub events: Vec<BatchEvent>,
    #[n(1)]
    pub utc_offset: i32,
}

/// Output of `agent_policy.format_batch`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct FormattedBatch {
    #[n(0)]
    pub message: String,
    #[n(1)]
    pub heard: String,
}

/// Output of `agent_policy.hops_of`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct HopCheck {
    #[n(0)]
    pub next_hops: u64,
    #[n(1)]
    pub max_hops: u64,
}

/// Pure orchestration policy for autonomous agents (`heiko.agent-policy`).
pub trait AgentPolicy: Send + Sync {
    /// Decides whether an agent's queued events may start a turn right now,
    /// enforcing coalescing window, retry backoff, pause, active run, and
    /// daily token cap.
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
