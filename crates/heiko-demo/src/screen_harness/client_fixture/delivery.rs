use std::{collections::BTreeMap, str::FromStr};

use heiko_ui_client::{
    operation::{OperationId, Outcome},
    read::{RawRecord, ReadState},
};
use heiko_ui_rune::shell::client_page::CommandReport;
use heiko_ui_state::client_operations::{Observation, Operations, State};
use serde::Deserialize;
use serde_json::{Value, json};

use super::View;

#[derive(Default)]
pub(super) struct Delivery {
    pub(super) operations: Operations,
    queued: Vec<Event>,
    rejected: BTreeMap<OperationId, Outcome>,
    pub(super) time: u64,
    writes: usize,
    notifications: usize,
    detached: bool,
}

struct Event {
    id: OperationId,
    ready: u64,
    held: bool,
    effect: Effect,
}

enum Effect {
    Answer(Outcome),
    Refresh,
}

impl Effect {
    fn name(&self) -> &'static str {
        match self {
            Self::Answer(_) => "answer",
            Self::Refresh => "refresh",
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Options {
    order: Order,
    hold_answer: bool,
    hold_refresh: bool,
    drop_answer: bool,
    delay_ms: u64,
    reject: bool,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Order {
    #[default]
    AnswerFirst,
    DataFirst,
}

impl View {
    pub(super) fn delivery_command(
        &mut self,
        runtime: &tokio::runtime::Runtime,
        action: &str,
        request: &Value,
    ) -> Result<Value, String> {
        if request["mount"].as_u64() != Some(self.instance) {
            return Err("the client fixture mount expired".to_owned());
        }
        match action {
            "client_deliver" => self.deliver(runtime, request),
            "client_advance" => {
                let elapsed = request["milliseconds"]
                    .as_u64()
                    .ok_or("advance needs integer milliseconds")?;
                self.delivery.time = self
                    .delivery
                    .time
                    .checked_add(elapsed)
                    .ok_or("fixture clock overflow")?;
                self.drain(runtime)?;
                Ok(json!({"time": self.delivery.time}))
            }
            "client_release" => {
                let id = request_id(request, self)?;
                let effect = request["effect"]
                    .as_str()
                    .ok_or("release needs answer or refresh")?;
                if !matches!(effect, "answer" | "refresh") {
                    return Err("release needs answer or refresh".to_owned());
                }
                for event in &mut self.delivery.queued {
                    if event.id == id && event.effect.name() == effect {
                        event.held = false;
                    }
                }
                self.drain(runtime)?;
                Ok(Value::Null)
            }
            "client_stats" => Ok(json!({
                "operations": self.requests.len(),
                "writes": self.delivery.writes,
                "notifications": self.delivery.notifications,
            })),
            "client_state" => {
                let id = request_id(request, self)?;
                let state = self
                    .delivery
                    .operations
                    .get(id)
                    .ok_or("unknown pending operation")?
                    .state();
                Ok(json!(state_name(state)))
            }
            "client_replace_record" => {
                let service = request["service"]
                    .as_str()
                    .ok_or("replace_record needs a service")?;
                let row: RawRecord =
                    serde_json::from_value(request["row"].clone())
                        .map_err(|error| format!("fixture record: {error}"))?;
                runtime.block_on(self.fixture.replace_record(service, row))?;
                Ok(Value::Null)
            }
            "client_detach" => {
                self.delivery.detached = true;
                self.delivery.operations.unmount(self.mounted.mount());
                self.runner.state_mut().unmount_client_page(&self.mounted);
                self.runner.invalidate();
                self.runner.settle();
                Ok(Value::Null)
            }
            _ => Err(format!("unknown fixture delivery action {action:?}")),
        }
    }

    fn deliver(
        &mut self,
        runtime: &tokio::runtime::Runtime,
        request: &Value,
    ) -> Result<Value, String> {
        let id = request_id(request, self)?;
        let options: Options = serde_json::from_value(
            request["options"].clone(),
        )
        .map_err(|error| format!("fixture delivery options: {error}"))?;
        let ready = self
            .delivery
            .time
            .checked_add(options.delay_ms)
            .ok_or("fixture clock overflow")?;
        let submission = &self.requests[&id];
        let key = submission.key();
        let outcome = if let Some(refused) = self.delivery.rejected.get(&id) {
            refused.clone()
        } else if options.reject
            && matches!(
                self.delivery.operations.get(id).map(|op| op.state()),
                Some(State::Queued)
            )
        {
            self.delivery.rejected.insert(id, Outcome::Denied);
            Outcome::Denied
        } else {
            let committed = runtime.block_on(
                self.fixture
                    .commit(&submission.operation, self.delivery.time),
            )?;
            self.delivery.writes += usize::from(committed.changed);
            committed.outcome
        };
        self.delivery.operations.acknowledge(&key.origin, id);
        self.runner
            .state()
            .report_client_command(&key, CommandReport::Admitted);
        let refresh =
            matches!(&outcome, Outcome::Applied { .. }).then_some(Event {
                id,
                ready,
                held: options.hold_refresh,
                effect: Effect::Refresh,
            });
        let answer = (!options.drop_answer).then_some(Event {
            id,
            ready,
            held: options.hold_answer,
            effect: Effect::Answer(outcome.clone()),
        });
        let order = match options.order {
            Order::AnswerFirst => [answer, refresh],
            Order::DataFirst => [refresh, answer],
        };
        self.delivery.queued.extend(order.into_iter().flatten());
        self.drain(runtime)?;
        let status = if options.drop_answer
            || options.hold_answer
            || options.delay_ms > 0
        {
            "waiting"
        } else {
            result_name(&outcome)
        };
        Ok(json!({"id": id, "status": status}))
    }

    fn drain(
        &mut self,
        runtime: &tokio::runtime::Runtime,
    ) -> Result<(), String> {
        while let Some(index) =
            self.delivery.queued.iter().position(|event| {
                !event.held && event.ready <= self.delivery.time
            })
        {
            let event = self.delivery.queued.remove(index);
            match event.effect {
                Effect::Answer(outcome) => {
                    let key = self.requests[&event.id].key();
                    if self.runner.state().report_client_command(
                        &key,
                        CommandReport::Outcome(outcome.clone()),
                    ) {
                        self.runner.invalidate();
                        self.runner.settle();
                    }
                    if self
                        .delivery
                        .operations
                        .answer(&self.fixture.origin(), event.id, outcome)
                        .is_some()
                    {
                        self.delivery.notifications += 1;
                    }
                }
                Effect::Refresh => {
                    let read = runtime
                        .block_on(self.fixture.read(self.mounted.query()))?;
                    if let ReadState::Ready(page) = &read
                        && let Some(pending) =
                            self.delivery.operations.get(event.id)
                    {
                        let target = pending.submission.target.clone();
                        let revision = page
                            .rows()
                            .iter()
                            .find(|row| row.reference.id == target.record)
                            .map(|row| row.reference.revision.clone());
                        let observation = Observation {
                            origin: self.fixture.origin(),
                            target,
                            revision,
                            verified_after: Some(event.id),
                        };
                        self.delivery.notifications += self
                            .delivery
                            .operations
                            .observe(&observation)
                            .len();
                    }
                    if !self.delivery.detached {
                        self.mounted.publish(&read)?;
                        self.runner.invalidate();
                        self.runner.settle();
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) fn request_id(
    request: &Value,
    view: &View,
) -> Result<OperationId, String> {
    let id = request["request"]
        .as_str()
        .and_then(|id| OperationId::from_str(id).ok())
        .filter(|id| view.requests.contains_key(id))
        .ok_or("request belongs to a different fixture or has expired")?;
    Ok(id)
}

pub(super) fn state_name(state: &State) -> &'static str {
    match state {
        State::Queued => "queued",
        State::Waiting => "waiting",
        State::AppliedAwaitingRefresh(_) => "applied_awaiting_refresh",
        State::Complete(_) => "complete",
        State::Rejected(_) => "rejected",
        State::Conflict(_) => "conflict",
        State::NeedsReview => "needs_review",
    }
}

fn result_name(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Accepted => "waiting",
        Outcome::Applied { .. } => "ok",
        Outcome::Invalid => "invalid",
        Outcome::Denied => "denied",
        Outcome::Conflict { .. } => "conflict",
        Outcome::Unsupported => "unsupported",
        Outcome::NeedsReview => "needs_review",
    }
}
