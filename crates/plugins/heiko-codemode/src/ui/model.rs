//! Retained UI state and formatting helpers for `heiko-codemode`.

use std::collections::BTreeMap;

use heiko_ui_plugin::{CallData, Fold, RunCx};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::store::{Record, Snapshot};

/// What a run's scripts kept in the store, as its records leave it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// The store's values, by key.
    pub store: Snapshot,
    /// The writes folded: one per script that wrote something.
    pub writes: usize,
    /// Private inference records; a start without a finish is interrupted.
    pub inference: Vec<crate::inference_trace::Record>,
}

impl Fold for State {
    type Record = Record;

    /// Folds one of the plugin's records: a script's store writes.
    fn apply(&mut self, record: Record, _run: &mut dyn RunCx) {
        match record {
            Record::Store(writes) => {
                writes.apply(&mut self.store);
                self.writes += 1;
            }
            Record::Inference(record) => self.inference.push(record),
            Record::Artifact(_) | Record::Context { .. } => {}
        }
    }
}

impl State {
    /// A start stays incomplete until a matching durable finish arrives.
    pub fn inference_statuses(&self) -> BTreeMap<String, &'static str> {
        inference_traces(self)
            .into_iter()
            .map(|(id, trace)| (id, trace.status()))
            .collect()
    }
}

/// The durable records belonging to one private inference trace.
#[derive(Default)]
pub struct TraceView<'a> {
    pub started: Option<&'a crate::inference_trace::Record>,
    pub reservations: Vec<u32>,
    pub finished: Option<&'a crate::inference_trace::Record>,
}

impl TraceView<'_> {
    pub fn status(&self) -> &'static str {
        match (self.started, self.finished) {
            (
                Some(_),
                Some(crate::inference_trace::Record::Finished {
                    complete: true,
                    error: None,
                    attempts,
                    ..
                }),
            ) if attempts
                .iter()
                .map(|attempt| attempt.number)
                .eq(self.reservations.iter().copied())
                && attempts.iter().all(|attempt| {
                    attempt.outcome
                        == crate::inference_trace::AttemptOutcome::Finished
                        && matches!(
                            attempt.usage_provenance,
                            crate::inference_trace::UsageProvenance::SdkReported
                                | crate::inference_trace::UsageProvenance::SdkZeroOrDefault
                        )
                }) =>
            {
                "finished"
            }
            (
                Some(_),
                Some(crate::inference_trace::Record::Finished {
                    complete: true,
                    error: Some(_),
                    attempts,
                    ..
                }),
            ) if attempts
                .iter()
                .map(|attempt| attempt.number)
                .eq(self.reservations.iter().copied())
                && attempts.iter().all(|attempt| {
                    attempt.outcome
                        == crate::inference_trace::AttemptOutcome::Finished
                        && matches!(
                            attempt.usage_provenance,
                            crate::inference_trace::UsageProvenance::SdkReported
                                | crate::inference_trace::UsageProvenance::SdkZeroOrDefault
                        )
                }) =>
            {
                "failed"
            }
            _ => "interrupted / incomplete",
        }
    }
}

/// Group the already folded records; a missing phase remains visible.
pub fn inference_traces(state: &State) -> BTreeMap<String, TraceView<'_>> {
    let mut traces = BTreeMap::<String, TraceView<'_>>::new();
    for record in &state.inference {
        let trace = traces.entry(record.trace_id().to_owned()).or_default();
        match record {
            crate::inference_trace::Record::Started { .. } => {
                trace.started = Some(record)
            }
            crate::inference_trace::Record::Attempt { number, .. } => {
                trace.reservations.push(*number)
            }
            crate::inference_trace::Record::Finished { .. } => {
                trace.finished = Some(record)
            }
        }
    }
    traces
}

/// `Script error:` item's message. A call that failed before the script
/// ran (a bad options line) has only its message.
pub fn failure(text: &str, failed: bool) -> Option<String> {
    if !failed {
        return None;
    }
    let Some((_, rest)) = text.split_once("\nOutput:\n") else {
        return Some(text.trim().to_owned());
    };
    let (_, error) = rest.rsplit_once("Script error:\n")?;
    // The list of calls made before it is the card's rows.
    let head = error.split("\n\n").next().unwrap_or(error);
    Some(head.trim().to_owned())
}

/// The script's source, from the call's arguments.
pub fn script(data: &CallData) -> &str {
    data.args
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The script's wall time, as the card's foot says it: `35 ms`,
/// `1.2 s`.
pub fn wall(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.1} s", ms as f64 / 1000.0)
    }
}

/// The id the script of the card `call_id` opens under: its UI state
/// key is this id's [`heiko_ui_plugin::tree::open_key`].
pub fn code_key(call_id: &str) -> String {
    format!("codemode-code-{call_id}")
}

/// The id the calls of the card `call_id` open under.
pub fn calls_key(call_id: &str) -> String {
    format!("codemode-calls-{call_id}")
}

/// The id what the script of the card `call_id` printed opens under.
pub fn printed_key(call_id: &str) -> String {
    format!("codemode-printed-{call_id}")
}

/// Its entry on the Plugins screen: the decider is optional.
pub fn description(decide: bool) -> String {
    if decide {
        "Lets agents run sandboxed scripts that compose tool calls in a \
         single step."
            .to_owned()
    } else {
        "Lets agents run sandboxed scripts that compose tool calls in a \
         single step — add a TypeSafe key in Models for in-script decisions."
            .to_owned()
    }
}
