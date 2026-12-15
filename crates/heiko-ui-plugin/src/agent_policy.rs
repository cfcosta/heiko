//! The `heiko.agent-policy` slot and service (ADR 0070): pure orchestration
//! policy for autonomous agents — schedule parsing & next-due calculation,
//! self-scheduled plan validation, coalescing/retry/daily-cap delivery gating,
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

/// Inputs to `agent_policy.next_due`: either initial scheduling (`fired_due =
/// None`) or advancing past `after` after firing at `fired_due`.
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
pub struct ScheduleEvalInput {
    #[n(0)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every: Option<String>,
    #[n(1)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[n(2)]
    #[serde(default)]
    pub days: Vec<String>,
    /// Current time (or reference time for `first_after`), in Unix seconds.
    #[n(3)]
    pub after: i64,
    /// When advancing after a firing, the due timestamp that just fired.
    #[n(4)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fired_due: Option<i64>,
    /// Precomputed local midnights for day offsets `0..8` from `after`
    /// (supplied by `heiko-clock` so DST and timezone offsets stay exact).
    #[n(5)]
    pub day_midnights: Vec<i64>,
    /// Precomputed weekday index (`0 = Mon .. 6 = Sun`) for each entry of
    /// `day_midnights`.
    #[n(6)]
    pub day_weekdays: Vec<usize>,
}

/// Inputs to `agent_policy.validate_plan`: validates a self-scheduled plan.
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
pub struct PlanInput {
    #[n(0)]
    pub name: String,
    #[n(1)]
    pub note: String,
    #[n(2)]
    #[serde(default, rename = "in", skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[n(3)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    /// Host-parsed Unix timestamp for `on` when `on` is set and valid.
    #[n(4)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_parsed: Option<i64>,
    /// Formatted local time string for `on_parsed` (for error messages).
    #[n(5)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_local: Option<String>,
    /// Example local date/time string shown when `on` cannot be parsed.
    #[n(6)]
    pub on_example: String,
    #[n(7)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every: Option<String>,
    #[n(8)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[n(9)]
    #[serde(default)]
    pub days: Vec<String>,
    #[n(10)]
    pub now: i64,
    /// Names of declared triggers on the agent's live version.
    #[n(11)]
    pub declared_triggers: Vec<String>,
    /// Number of plans currently scheduled (excluding any replaced entry).
    #[n(12)]
    pub current_count: usize,
    /// Whether `name` already exists in the agent's scheduled map.
    #[n(13)]
    pub replacing: bool,
    #[n(14)]
    pub day_midnights: Vec<i64>,
    #[n(15)]
    pub day_weekdays: Vec<usize>,
}

/// Validated schedule kind returned by `agent_policy.validate_plan`.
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
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ValidatedWhen {
    #[n(0)]
    Once {
        #[n(0)]
        at: i64,
    },
    #[n(1)]
    Every {
        #[n(0)]
        every: String,
    },
    #[n(2)]
    Daily {
        #[n(0)]
        at: String,
        #[n(1)]
        #[serde(default)]
        days: Vec<String>,
    },
}

/// Output of `agent_policy.validate_plan`.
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
pub struct ValidatedPlan {
    #[n(0)]
    pub name: String,
    #[n(1)]
    pub note: String,
    #[n(2)]
    pub when: ValidatedWhen,
    #[n(3)]
    pub next: i64,
}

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
    #[cbor(n(4), with = "heiko_ai::cbor_json")]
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
    /// Parses/validates a schedule (`every` or `at` + `days`) and returns the
    /// next due Unix timestamp.
    fn next_due<'a>(
        &'a self,
        input: ScheduleEvalInput,
    ) -> HostFuture<'a, Result<i64, String>>;

    /// Validates a self-scheduled plan and computes its first due timestamp.
    fn validate_plan<'a>(
        &'a self,
        input: PlanInput,
    ) -> HostFuture<'a, Result<ValidatedPlan, String>>;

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
