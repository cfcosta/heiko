//! Private inference records and budget recovery for one session.
use std::collections::{BTreeMap, btree_map::Entry};

use heiko_agent::plugin::AskReport;
use heiko_ai::{message::Usage, responses::request::ReasoningEffort};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub const MAX_RAW_OUTPUT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
pub enum Record {
    Started {
        trace_id: Uuid,
        task: String,
        context: Value,
        schema: Option<Value>,
        model: String,
        effort: Option<ReasoningEffort>,
    },
    Attempt {
        trace_id: Uuid,
        number: usize,
    },
    Finished {
        trace_id: Uuid,
        result: Result<Value, String>,
        raw_output: Option<RawOutput>,
        attempts: Attempts,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RawOutput {
    Full(String),
    Prefix(String),
}

impl RawOutput {
    pub fn capture(raw: &str) -> Self {
        if raw.len() <= MAX_RAW_OUTPUT_BYTES {
            Self::Full(raw.to_owned())
        } else {
            Self::Prefix(
                raw[..raw.floor_char_boundary(MAX_RAW_OUTPUT_BYTES)].to_owned(),
            )
        }
    }
}

/// In reservation order. A missing report means cancellation cut off an
/// admission or dropped a permit before the provider could finish.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Attempts(pub Vec<Option<AskReport>>);

impl Attempts {
    pub fn usage(&self) -> Usage {
        let mut total = Usage::default();
        for usage in self.0.iter().flatten().filter_map(AskReport::usage) {
            total += usage;
        }
        total
    }

    pub fn complete(&self) -> bool {
        self.0
            .iter()
            .all(|report| report.as_ref().is_some_and(AskReport::is_final))
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct RestoredBudget {
    pub calls: usize,
    pub usage: Usage,
    pub incomplete_attempt: bool,
}

enum Trace {
    Open { reserved: usize },
    Closed,
}

/// Storage selects the session and plugin before handing us records.
/// Different recursive calls may interleave, but each call reserves in
/// order, consumes each slot once and closes at most once.
pub fn restore_budget(records: &[Value]) -> Result<RestoredBudget, String> {
    let mut traces = BTreeMap::new();
    let mut budget = RestoredBudget::default();
    for value in records.iter().filter(|v| v["kind"] == "inference") {
        let record: crate::store::Record =
            serde_json::from_value(value.clone()).map_err(|error| {
                format!("invalid inference record: {error}")
            })?;
        let crate::store::Record::Inference(record) = record else {
            continue;
        };
        match record {
            Record::Started { trace_id, .. } => {
                let Entry::Vacant(start) = traces.entry(trace_id) else {
                    return Err("duplicate inference start".into());
                };
                start.insert(Trace::Open { reserved: 0 });
            }
            Record::Attempt { trace_id, number } => {
                let Some(Trace::Open { reserved }) = traces.get_mut(&trace_id)
                else {
                    return Err("attempt outside open inference".into());
                };
                if number != *reserved + 1 {
                    return Err("invalid inference attempt reservation".into());
                }
                *reserved = number;
                budget.calls += 1;
            }
            Record::Finished {
                trace_id, attempts, ..
            } => {
                let Some(Trace::Open { reserved }) =
                    traces.insert(trace_id, Trace::Closed)
                else {
                    return Err("completion outside open inference".into());
                };
                // A cancellation can interrupt the last reservation write.
                // Only an unreported final slot can lack a stored reservation.
                match attempts.0.get(reserved..) {
                    Some([]) => {}
                    Some([None]) => budget.calls += 1,
                    _ => {
                        return Err(
                            "inference attempts do not match reservations"
                                .into(),
                        );
                    }
                }
                budget.usage += &attempts.usage();
                budget.incomplete_attempt |= !attempts.complete();
            }
        }
    }
    budget.incomplete_attempt |= traces
        .values()
        .any(|t| matches!(t, Trace::Open { reserved: 1.. }));
    Ok(budget)
}
