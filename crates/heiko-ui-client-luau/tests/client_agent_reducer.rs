use std::collections::BTreeMap;

use mlua::{Function, Lua, LuaSerdeExt, Table, Value as LuaValue};
use serde_json::{Value, json};

const SOURCE: &str =
    include_str!("../../../client/default/src/new-agent-state.luau");
const INSTANCE: &str = "window-form";
const REPOSITORY: &str = "created-repository";
const CHAT: &str = "created-chat";

#[derive(Clone, Copy)]
enum Choice {
    Submit,
    Edit,
    Leave,
    Success,
    Failure,
    StaleSuccess,
    StaleFailure,
    Chat,
    UnrelatedChat,
}

impl Choice {
    const ALL: [Self; 9] = [
        Self::Submit,
        Self::Edit,
        Self::Leave,
        Self::Success,
        Self::Failure,
        Self::StaleSuccess,
        Self::StaleFailure,
        Self::Chat,
        Self::UnrelatedChat,
    ];
}

#[derive(Clone)]
struct Draft {
    revision: String,
    name: String,
    purpose: String,
}

impl Draft {
    fn new(version: usize) -> Self {
        Self {
            revision: format!("draft-{version}"),
            name: format!("agent-{version}"),
            purpose: format!("purpose-{version}"),
        }
    }

    fn value(&self) -> Value {
        json!({"revision":self.revision,"name":self.name,"purpose":self.purpose})
    }
}

struct Attempt {
    id: String,
    revision: String,
}

#[derive(PartialEq, Eq)]
enum Resolution {
    Pending,
    Rejected,
    Unknown,
    Applied(String),
}

struct Oracle {
    draft: Draft,
    attempt: Option<Attempt>,
    resolution: Resolution,
    visible: BTreeMap<String, String>,
    open: bool,
    navigated: bool,
}

impl Oracle {
    fn new() -> Self {
        Self {
            draft: Draft::new(0),
            attempt: None,
            resolution: Resolution::Pending,
            visible: BTreeMap::new(),
            open: true,
            navigated: false,
        }
    }

    fn phase(&self) -> &str {
        match (&self.resolution, self.open, self.navigated, &self.attempt) {
            (_, false, _, _) => "detached",
            (_, _, true, _) => "complete",
            (Resolution::Rejected, _, _, _) => "rejected",
            (Resolution::Unknown, _, _, _) => "needs_review",
            (Resolution::Applied(_), _, _, _) => "waiting_for_chat",
            (_, _, _, Some(_)) => "pending",
            _ => "editing",
        }
    }

    fn attempt_json(&self) -> Value {
        self.attempt.as_ref().map_or(Value::Null, |attempt| {
            json!({"instance":INSTANCE,"id":attempt.id,"submitted_revision":attempt.revision})
        })
    }

    fn event(&self, choice: Choice, step: usize) -> Value {
        let current = || {
            self.attempt
                .as_ref()
                .map_or("no-attempt", |a| a.id.as_str())
        };
        let result = |id: &str, status, repo| {
            let mut event = json!({"kind":"reply","instance":INSTANCE,"id":id,"status":status});
            if let Some(repo) = repo {
                event["repository"] = json!(repo);
            }
            event
        };
        match choice {
            Choice::Submit => {
                json!({"kind":"submit","id":format!("native-{step}")})
            }
            Choice::Edit => {
                json!({"kind":"edit","draft":Draft::new(step).value()})
            }
            Choice::Leave => json!({"kind":"leave"}),
            Choice::Success => result(current(), "applied", Some(REPOSITORY)),
            Choice::Failure => result(current(), "rejected", None),
            Choice::StaleSuccess => {
                result("old-native", "applied", Some("old-repository"))
            }
            Choice::StaleFailure => result("old-native", "rejected", None),
            Choice::Chat => {
                json!({"kind":"chat","repository":REPOSITORY,"run":CHAT})
            }
            Choice::UnrelatedChat => {
                json!({"kind":"chat","repository":"unrelated-repository","run":"unrelated-chat"})
            }
        }
    }

    fn apply(&mut self, event: &Value) -> Value {
        if !self.open {
            return Value::Null;
        }
        match event["kind"].as_str().unwrap() {
            "edit" => {
                self.draft = Draft {
                    revision: event["draft"]["revision"]
                        .as_str()
                        .unwrap()
                        .into(),
                    name: event["draft"]["name"].as_str().unwrap().into(),
                    purpose: event["draft"]["purpose"].as_str().unwrap().into(),
                };
                if self.resolution == Resolution::Rejected || self.navigated {
                    self.resolution = Resolution::Pending;
                    self.navigated = false;
                }
            }
            "submit"
                if self.attempt.is_none()
                    && !self.navigated
                    && !self.draft.name.is_empty() =>
            {
                self.attempt = Some(Attempt {
                    id: event["id"].as_str().unwrap().to_owned(),
                    revision: self.draft.revision.clone(),
                });
                self.resolution = Resolution::Pending;
                self.visible.clear();
                return json!({"kind":"create","attempt":self.attempt_json(),"draft":self.draft.value()});
            }
            "leave" => {
                self.open = false;
                self.attempt = None;
                self.resolution = Resolution::Pending;
                self.visible.clear();
            }
            "chat" if self.attempt.is_some() => {
                let repo = event["repository"].as_str().unwrap();
                if let Some(run) = event["run"].as_str() {
                    self.visible.insert(repo.to_owned(), run.to_owned());
                } else {
                    self.visible.remove(repo);
                }
            }
            "reply"
                if self
                    .attempt
                    .as_ref()
                    .is_some_and(|a| event["id"] == a.id)
                    && event["instance"] == INSTANCE
                    && matches!(
                        self.resolution,
                        Resolution::Pending | Resolution::Unknown
                    ) =>
            {
                self.resolution = match event["status"].as_str().unwrap() {
                    "applied" => Resolution::Applied(
                        event["repository"].as_str().unwrap().into(),
                    ),
                    "needs_review" => Resolution::Unknown,
                    "rejected" => {
                        self.attempt = None;
                        self.visible.clear();
                        Resolution::Rejected
                    }
                    _ => unreachable!(),
                };
            }
            "recover"
                if self.attempt.is_none()
                    && event["attempt"]["instance"] == INSTANCE =>
            {
                self.attempt = Some(Attempt {
                    id: event["attempt"]["id"].as_str().unwrap().into(),
                    revision: event["attempt"]["submitted_revision"]
                        .as_str()
                        .unwrap()
                        .into(),
                });
                self.resolution = Resolution::Unknown;
            }
            _ => {}
        }

        let Resolution::Applied(repository) = &self.resolution else {
            return Value::Null;
        };
        let Some(run) = self.visible.get(repository) else {
            return Value::Null;
        };
        let effect =
            json!({"kind":"navigate","repository":repository,"run":run});
        if self.attempt.as_ref().unwrap().revision == self.draft.revision {
            self.draft.name.clear();
            self.draft.purpose.clear();
        }
        self.navigated = true;
        self.attempt = None;
        self.resolution = Resolution::Pending;
        self.visible.clear();
        effect
    }

    fn state(&self) -> Value {
        let mut value = json!({
            "instance":INSTANCE, "phase":self.phase(), "draft":self.draft.value(),
            "chats":self.visible, "chat_count":self.visible.len(),
        });
        if let Some(attempt) = &self.attempt {
            value["attempt"] = json!({
                "instance":INSTANCE, "id":attempt.id, "submitted_revision":attempt.revision,
            });
        }
        if let Resolution::Applied(repository) = &self.resolution {
            value["repository"] = json!(repository);
        }
        value
    }
}

struct Vm {
    lua: Lua,
    init: Function,
    update: Function,
}

impl Vm {
    fn new(source: &str) -> Self {
        let lua = Lua::new();
        let module: Table = lua.load(source).eval().unwrap();
        Self {
            init: module.get("init").unwrap(),
            update: module.get("update").unwrap(),
            lua,
        }
    }

    fn start(&self) -> Table {
        self.init
            .call((
                INSTANCE,
                self.lua.to_value(&Draft::new(0).value()).unwrap(),
            ))
            .unwrap()
    }

    fn step(&self, state: &Table, event: &Value) -> (Table, Value) {
        let (next, effect): (Table, LuaValue) = self
            .update
            .call((state.clone(), self.lua.to_value(event).unwrap()))
            .unwrap();
        (next, self.lua.from_value(effect).unwrap())
    }

    fn state(&self, state: &Table) -> Value {
        let mut value: Value =
            self.lua.from_value(LuaValue::Table(state.clone())).unwrap();
        if value["chats"] == Value::Array(Vec::new()) {
            value["chats"] = json!({});
        }
        value
    }
}

#[test]
fn client_agent_reducer_matches_the_oracle_for_all_59049_traces() {
    const DEPTH: usize = 5;
    let vm = Vm::new(SOURCE);
    let cases = Choice::ALL.len().pow(DEPTH as u32);
    let mut traces = 0;
    for trace in 0..cases {
        let mut sequence = trace;
        let mut model = Oracle::new();
        let mut state = vm.start();
        for step in 0..=DEPTH {
            let choice = if step == 0 {
                Choice::Submit
            } else {
                let choice = Choice::ALL[sequence % Choice::ALL.len()];
                sequence /= Choice::ALL.len();
                choice
            };
            let event = model.event(choice, step);
            let prior = model.state();
            let wanted = model.apply(&event);
            let (next, emitted) = vm.step(&state, &event);
            assert_eq!(
                vm.state(&state),
                prior,
                "mutated input for trace {trace}, step {step}"
            );
            assert_eq!(
                emitted, wanted,
                "effect for trace {trace}, step {step}"
            );
            assert_eq!(
                vm.state(&next),
                model.state(),
                "state for trace {trace}, step {step}"
            );
            state = next;
        }
        traces += 1;
    }
    assert_eq!(traces, 59_049);
}

#[test]
fn client_agent_reducer_recovery_and_stale_reply_check() {
    let vm = Vm::new(SOURCE);
    let scenarios = [
        json!({"kind":"recover","attempt":{"instance":INSTANCE,"id":"native-0","submitted_revision":"draft-0"}}),
        json!({"kind":"submit","id":"cannot-retry"}),
        json!({"kind":"reply","instance":"other-form","id":"native-0","status":"rejected"}),
        json!({"kind":"edit","draft":Draft::new(1).value()}),
        json!({"kind":"reply","instance":INSTANCE,"id":"native-0","status":"needs_review"}),
        json!({"kind":"chat","repository":REPOSITORY,"run":CHAT}),
        json!({"kind":"reply","instance":INSTANCE,"id":"native-0","status":"applied","repository":REPOSITORY}),
        json!({"kind":"reply","instance":INSTANCE,"id":"native-0","status":"applied","repository":REPOSITORY}),
    ];
    let mut oracle = Oracle::new();
    let mut state = vm.start();
    for event in scenarios {
        let (next, actual) = vm.step(&state, &event);
        assert_eq!(actual, oracle.apply(&event), "{event}");
        assert_eq!(vm.state(&next), oracle.state(), "{event}");
        state = next;
    }
    assert_eq!(oracle.draft.name, "agent-1");
    assert_eq!(oracle.phase(), "complete");

    let without_id =
        SOURCE.replace("            or attempt.id ~= event.id\n", "");
    assert_ne!(SOURCE, without_id);
    for (source, phase) in
        [(SOURCE, "pending"), (without_id.as_str(), "rejected")]
    {
        let vm = Vm::new(source);
        let submit = json!({"kind":"submit","id":"new"});
        let (pending, _) = vm.step(&vm.start(), &submit);
        let stale = json!({"kind":"reply","id":"old","instance":INSTANCE,"status":"rejected"});
        let (after, _) = vm.step(&pending, &stale);
        assert_eq!(vm.state(&after)["phase"], phase);
    }
}
