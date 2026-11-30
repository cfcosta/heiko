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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleEvalInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default)]
    pub days: Vec<String>,
    /// Current time (or reference time for `first_after`), in Unix seconds.
    pub after: i64,
    /// When advancing after a firing, the due timestamp that just fired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fired_due: Option<i64>,
    /// Precomputed local midnights for day offsets `0..8` from `after`
    /// (supplied by `heiko-clock` so DST and timezone offsets stay exact).
    pub day_midnights: Vec<i64>,
    /// Precomputed weekday index (`0 = Mon .. 6 = Sun`) for each entry of
    /// `day_midnights`.
    pub day_weekdays: Vec<usize>,
}

/// Inputs to `agent_policy.validate_plan`: validates a self-scheduled plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanInput {
    pub name: String,
    pub note: String,
    #[serde(default, rename = "in", skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    /// Host-parsed Unix timestamp for `on` when `on` is set and valid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_parsed: Option<i64>,
    /// Formatted local time string for `on_parsed` (for error messages).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_local: Option<String>,
    /// Example local date/time string shown when `on` cannot be parsed.
    pub on_example: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default)]
    pub days: Vec<String>,
    pub now: i64,
    /// Names of declared triggers on the agent's live version.
    pub declared_triggers: Vec<String>,
    /// Number of plans currently scheduled (excluding any replaced entry).
    pub current_count: usize,
    /// Whether `name` already exists in the agent's scheduled map.
    pub replacing: bool,
    pub day_midnights: Vec<i64>,
    pub day_weekdays: Vec<usize>,
}

/// Validated schedule kind returned by `agent_policy.validate_plan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ValidatedWhen {
    Once {
        at: i64,
    },
    Every {
        every: String,
    },
    Daily {
        at: String,
        #[serde(default)]
        days: Vec<String>,
    },
}

/// Output of `agent_policy.validate_plan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidatedPlan {
    pub name: String,
    pub note: String,
    pub when: ValidatedWhen,
    pub next: i64,
}

/// Inputs to `agent_policy.decide_delivery`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryInput {
    pub now: i64,
    pub day: String,
    pub paused: bool,
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_oldest: Option<i64>,
    pub queue_len: usize,
    pub used_today: u64,
    pub daily_cap: u64,
    pub extra_today: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_day: Option<String>,
    pub window_secs: u64,
}

/// Output of `agent_policy.decide_delivery`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryDecision {
    /// Whether queued events should be delivered to a turn right now.
    pub deliver: bool,
    /// One of `"waiting"`, `"working"`, `"paused"`, `"at_cap"`.
    pub status: String,
    /// Effective daily token cap for `day`.
    pub cap_today: u64,
    /// Seconds to wait before retrying after a failed turn start.
    pub retry_secs: i64,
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
