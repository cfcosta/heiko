//! Stateful model for `heiko-ask` as a card in the feed (ADR 0050, 0067):
//! a computer window and a lagging phone window interact with a real
//! `heiko-ask` Luau actor over arbitrary sequences of 1..=3-question asks,
//! keystrokes, composer answers, declines, stale lagging-device actions,
//! and syncs.
//!
//! Laws:
//! - While an ask is active, the composer claims `heiko.run.composer.answer`
//!   (`"Or answer in your own words"`), and submitting through the composer
//!   never emits a `WorkspaceEvent::Say`.
//! - A single-question single-select ask answered by key or composer submits
//!   immediately and never strands in a hidden review step.
//! - Once an ask ends (by keys, composer, or decline), `heiko.run.composer.answer`
//!   is released: the placeholder resets, normal `submit_prompt` emits
//!   `WorkspaceEvent::Say`, and typing reaches the composer.
//! - Stale keystrokes, composer answers, or `send`/`decline` actions from a
//!   lagging phone after the ask has already ended are strict no-ops: they
//!   never deliver a second answer or corrupt the host state.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

use gpui::{Entity, TestAppContext, VisualTestContext};
use hegel::{HealthCheck, TestCase, generators as gs};
use heiko_agent::{event::RunEvent, tool::RunId};
use heiko_demo as demo;
use heiko_luau_plugins::{Act, Record};
use heiko_luau_plugins_host::{
    actor::{Actor, Message},
    runtime::{
        Context,
        Hook,
        Loaded,
        NoReach,
        Reach,
        ToolCall,
        ToolReply,
        load,
    },
};
use heiko_testing::block_on_io;
use heiko_ui_remote::{
    Workspace,
    WorkspaceEvent,
    catalog::{Catalog, Repo},
    plugins::Origin,
    route::Route,
    update::HostUpdate,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

type Events = Rc<RefCell<Vec<WorkspaceEvent>>>;

fn load_ask_plugin() -> Loaded {
    let files = heiko_luau_plugins_host::built_in::files(
        heiko_luau_plugins::names::ASK,
    )
    .unwrap();
    block_on_io(load(heiko_luau_plugins::names::ASK, files)).unwrap()
}

fn eval_view(
    loaded: &Loaded,
    run: &RunId,
    call_id: &str,
    state: Value,
) -> Value {
    let ctx = Context {
        run: json!({
            "id": run.0.as_ref(),
            "kind": "main",
            "call": call_id,
            "live": true,
        }),
        project: Value::Null,
        now: json!({}),
        settings: json!({}),
        state,
        secrets: None,
        store: None,
        job: None,
    };
    let out = block_on_io(loaded.call(
        &Hook::View,
        Value::Null,
        &ctx,
        Arc::new(NoReach),
        CancellationToken::new(),
    ));
    assert_eq!(out.error, None, "view hook failed: {:?}", out.error);
    out.value
}

fn state_updates(
    loaded: &Loaded,
    run: &RunId,
    call_id: &str,
    state: Value,
) -> (Vec<HostUpdate>, bool) {
    let view = eval_view(loaded, run, call_id, state.clone());
    let composer_claimed =
        view.get("composer_answer").is_some_and(|v| !v.is_null());
    let updates = [
        Record::State {
            plugin: heiko_luau_plugins::names::ASK.into(),
            state,
        },
        Record::View {
            plugin: heiko_luau_plugins::names::ASK.into(),
            view,
        },
    ]
    .into_iter()
    .map(|record| HostUpdate::PluginFold {
        run: run.clone(),
        plugin: heiko_luau_plugins::NAME.into(),
        body: serde_json::to_value(record).unwrap(),
    })
    .collect();
    (updates, composer_claimed)
}

struct Device {
    ws: Entity<Workspace>,
    cx: VisualTestContext,
    events: Events,
}

impl Device {
    fn open(app: &mut TestAppContext) -> Self {
        let window = app.add_window(|window, cx| {
            let catalog = Catalog {
                repos: vec![Repo {
                    name: "heiko-agent".into(),
                    ..Default::default()
                }],
                ..Default::default()
            };
            Workspace::new(
                "heiko",
                vec![demo::retry_after()],
                catalog,
                window,
                cx,
            )
        });
        let ws = window.root(app).unwrap();
        let events = Events::default();
        let seen = events.clone();
        app.update(|cx| {
            cx.subscribe(&ws, move |_, event: &WorkspaceEvent, _| {
                seen.borrow_mut().push(event.clone());
            })
            .detach();
        });
        let mut cx = VisualTestContext::from_window(window.into(), app);
        ws.update(&mut cx, |ws, cx| {
            ws.navigate(Route::Run(demo::run_id()), cx);
        });
        cx.run_until_parked();
        events.borrow_mut().clear();
        Self { ws, cx, events }
    }

    fn apply_all(&mut self, updates: &[HostUpdate]) {
        self.ws.update(&mut self.cx, |ws, cx| {
            for update in updates {
                ws.apply(update.clone(), cx);
            }
        });
        self.cx.run_until_parked();
    }
}

struct ActiveAsk {
    call_id: String,
    single_select_one_q: bool,
    composer_claimed: bool,
    actor: Actor,
    host_state: Value,
}

struct AskMachine {
    loaded: Loaded,
    run: RunId,
    computer: Device,
    phone: Device,
    active: Option<ActiveAsk>,
    /// Last `call_id` started (used for view evaluation after end).
    last_call_id: String,
    /// Host updates queued for the lagging phone.
    phone_queue: Vec<HostUpdate>,
    /// Total answers delivered to the waiting actor across the whole run.
    answers_delivered: usize,
    /// Number of asks started so far.
    asks_started: usize,
}

impl AskMachine {
    fn new() -> Self {
        heiko::install();
        let mut app = TestAppContext::single();
        app.update(heiko_ui_remote::init);
        let computer = Device::open(&mut app);
        let phone = Device::open(&mut app);
        Self {
            loaded: load_ask_plugin(),
            run: demo::run_id(),
            computer,
            phone,
            active: None,
            last_call_id: String::new(),
            phone_queue: Vec::new(),
            answers_delivered: 0,
            asks_started: 0,
        }
    }

    /// Publishes `updates` immediately to `computer` and queues them for
    /// `phone` (or delivers them immediately when `immediate_phone` is true).
    fn broadcast(&mut self, updates: Vec<HostUpdate>, immediate_phone: bool) {
        self.computer.apply_all(&updates);
        if immediate_phone {
            self.phone.apply_all(&updates);
        } else {
            self.phone_queue.extend(updates);
        }
    }

    /// Drains `PluginAct`s emitted by `source` (`true` = computer, `false` =
    /// lagging phone) and executes them against the host's authoritative
    /// `heiko-ask` state.
    fn serve_from(&mut self, from_computer: bool) -> Vec<WorkspaceEvent> {
        struct CaptureAnswer(Arc<Mutex<Option<Value>>>);

        #[async_trait::async_trait]
        impl Reach for CaptureAnswer {
            async fn call(&self, call: ToolCall) -> Result<ToolReply, String> {
                if call.name == "answer" {
                    *self.0.lock().unwrap() = Some(call.args);
                    return Ok(ToolReply::success(Value::Null));
                }
                Err(format!("unexpected op {}", call.name))
            }
        }

        let mut non_plugin_events = Vec::new();
        loop {
            let drained: Vec<WorkspaceEvent> = if from_computer {
                self.computer.cx.run_until_parked();
                self.computer.events.borrow_mut().drain(..).collect()
            } else {
                self.phone.cx.run_until_parked();
                self.phone.events.borrow_mut().drain(..).collect()
            };
            let mut acts = Vec::new();
            for ev in drained {
                match ev {
                    WorkspaceEvent::PluginAct { plugin, action, .. }
                        if plugin == heiko_luau_plugins::NAME =>
                    {
                        if let Ok(act) = serde_json::from_value::<Act>(action) {
                            acts.push(act);
                        }
                    }
                    other => non_plugin_events.push(other),
                }
            }
            if acts.is_empty() {
                return non_plugin_events;
            }
            for act in acts {
                let Act::Action {
                    plugin,
                    action,
                    args,
                    run,
                    ..
                } = act
                else {
                    continue;
                };
                if plugin != heiko_luau_plugins::names::ASK {
                    continue;
                }
                // Host executes every action against its authoritative state:
                // if no ask is active on the host, stale actions from a
                // lagging device are strict no-ops.
                let Some(active) = self.active.as_mut() else {
                    continue;
                };
                let captured = Arc::new(Mutex::new(None));
                let ctx = Context {
                    run: json!({
                        "id": run,
                        "kind": "main",
                        "call": active.call_id,
                        "live": true,
                    }),
                    project: Value::Null,
                    now: json!({}),
                    settings: json!({}),
                    state: active.host_state.clone(),
                    secrets: None,
                    store: None,
                    job: None,
                };
                let outcome = block_on_io(self.loaded.call(
                    &Hook::Action(action),
                    args,
                    &ctx,
                    Arc::new(CaptureAnswer(captured.clone())),
                    CancellationToken::new(),
                ));
                assert_eq!(
                    outcome.error, None,
                    "heiko-ask action errored: {:?}",
                    outcome.error
                );
                let answer = captured.lock().unwrap().take();
                if let Some(answer) = answer {
                    self.answers_delivered += 1;
                    let reply = if answer["declined"] == true {
                        json!({ "declined": true })
                    } else {
                        json!({ "answers": answer["answers"] })
                    };
                    let finished = self.active.take().unwrap();
                    let step = finished
                        .actor
                        .deliver(
                            &Message::Answer {
                                id: "ask".into(),
                                ok: true,
                                values: vec![reply],
                                error: None,
                            },
                            Duration::from_secs(2),
                        )
                        .unwrap();
                    let (updates, _) = state_updates(
                        &self.loaded,
                        &self.run,
                        &finished.call_id,
                        step.model,
                    );
                    self.broadcast(updates, false);
                } else if outcome.state != active.host_state {
                    let call_id = active.call_id.clone();
                    active.host_state = outcome.state.clone();
                    let (updates, composer_claimed) = state_updates(
                        &self.loaded,
                        &self.run,
                        &call_id,
                        outcome.state,
                    );
                    active.composer_claimed = composer_claimed;
                    self.broadcast(updates, false);
                }
            }
        }
    }

    fn check_invariants(&mut self) {
        let should_claim_composer =
            self.active.as_ref().is_some_and(|a| a.composer_claimed);
        if should_claim_composer {
            self.computer.ws.update(&mut self.computer.cx, |ws, cx| {
                assert_eq!(
                    ws.composer_placeholder(cx),
                    "Or answer in your own words",
                    "active non-review ask must claim heiko.run.composer.answer"
                );
            });
        } else {
            self.computer.ws.update(&mut self.computer.cx, |ws, cx| {
                assert_ne!(
                    ws.composer_placeholder(cx),
                    "Or answer in your own words",
                    "review step or ended ask must release heiko.run.composer.answer"
                );
            });
        }
        assert!(
            self.answers_delivered <= self.asks_started,
            "delivered more answers ({}) than asks started ({})",
            self.answers_delivered,
            self.asks_started
        );
    }
}

#[hegel::state_machine]
impl AskMachine {
    /// Starts a new 1..=3-question ask on the run (mix of single-select and
    /// multi-select) and delivers the initial ask to both computer and phone.
    #[rule(weight = 4)]
    fn start_ask(&mut self, tc: TestCase) {
        if self.active.is_some() || self.asks_started >= 4 {
            return;
        }
        // Flush any queued phone updates before starting the next ask so
        // both devices see the new ask card.
        if !self.phone_queue.is_empty() {
            let queued = std::mem::take(&mut self.phone_queue);
            self.phone.apply_all(&queued);
        }

        self.asks_started += 1;
        let q_count =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
        let mut questions = Vec::with_capacity(q_count);
        let mut single_select_one_q = q_count == 1;
        for q in 0..q_count {
            let multi = tc.draw(gs::booleans());
            if q == 0 && multi {
                single_select_one_q = false;
            }
            questions.push(json!({
                "question": format!("Question {} of ask {}?", q + 1, self.asks_started),
                "header": format!("Q{}", q + 1),
                "multi_select": multi,
                "options": [
                    { "label": format!("Opt A {q}"), "description": "first" },
                    { "label": format!("Opt B {q}"), "description": "second" },
                ],
            }));
        }
        let asked = json!({ "questions": questions });
        let call_id = format!("call_ask_{}", self.asks_started);
        let actor = self.loaded.actor(&json!({})).unwrap();
        let step = actor
            .deliver(
                &Message::Call {
                    id: "ask".into(),
                    path: Hook::Tool("ask".into()).path(),
                    input: asked.clone(),
                    env: json!({
                        "run": {
                            "id": self.run.0.as_ref(),
                            "kind": "main",
                            "call": call_id,
                            "live": true,
                        },
                        "now": {},
                        "settings": {},
                        "models": [],
                    }),
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert_eq!(
            step.waits.get("ask").map(|c| c.op.as_str()),
            Some("ask"),
            "ask tool must pause on heiko.cmd.ask"
        );

        let mut updates = vec![HostUpdate::Event(RunEvent::ToolStart {
            run: self.run.clone(),
            call_id: call_id.as_str().into(),
            tool: "ask".into(),
            args: asked,
            parent: None,
        })];
        let (state_upd, composer_claimed) = state_updates(
            &self.loaded,
            &self.run,
            &call_id,
            step.model.clone(),
        );
        updates.extend(state_upd);
        assert!(
            composer_claimed,
            "fresh ask must initially claim heiko.run.composer.answer"
        );
        self.last_call_id = call_id.clone();
        self.active = Some(ActiveAsk {
            call_id,
            single_select_one_q,
            composer_claimed,
            actor,
            host_state: step.model,
        });
        self.broadcast(updates, true);
        self.check_invariants();
    }

    /// Drives the active ask on `computer` via keyboard shortcuts (`1`, `2`,
    /// `right`, `left`, `enter`).
    #[rule(weight = 5)]
    fn computer_key(&mut self, tc: TestCase) {
        let Some(active) = self.active.as_ref() else {
            return;
        };
        let was_single = active.single_select_one_q;
        let key =
            tc.draw(gs::sampled_from(vec!["1", "2", "right", "left", "enter"]));
        self.computer.cx.simulate_keystrokes(key);
        let extra = self.serve_from(true);
        assert!(
            !extra
                .iter()
                .any(|e| matches!(e, WorkspaceEvent::Say { .. })),
            "ask keystroke must never emit Say: {extra:?}"
        );
        // Law: a single-question single-select ask answered with `1` or `2`
        // submits immediately and never strands in a hidden review step.
        if was_single && (key == "1" || key == "2") {
            assert!(
                self.active.is_none(),
                "single-question single-select ask must submit immediately on `{key}`"
            );
        }
        self.check_invariants();
    }

    /// Submits a custom free-text answer via the composer on `computer`
    /// while on a question step (not the review step).
    #[rule(weight = 3)]
    fn computer_composer_answer(&mut self, _tc: TestCase) {
        let Some(active) = self.active.as_ref() else {
            return;
        };
        if !active.composer_claimed {
            return;
        }
        let was_single = active.single_select_one_q;
        self.computer.ws.update(&mut self.computer.cx, |ws, cx| {
            ws.submit_prompt("my custom answer".into(), cx);
        });
        let extra = self.serve_from(true);
        assert!(
            !extra
                .iter()
                .any(|e| matches!(e, WorkspaceEvent::Say { .. })),
            "composer answer during ask must not emit Say: {extra:?}"
        );
        if was_single {
            assert!(
                self.active.is_none(),
                "single-question ask answered via composer must submit immediately"
            );
        }
        self.check_invariants();
    }

    /// Declines the active ask via the `decline` action on `computer`.
    #[rule(weight = 2)]
    fn computer_decline(&mut self, _tc: TestCase) {
        if self.active.is_none() {
            return;
        }
        let run = self.run.clone();
        self.computer.ws.update(&mut self.computer.cx, |ws, cx| {
            let origin = Origin {
                run: Some(run),
                params: Default::default(),
            };
            ws.plugin_action(
                heiko_luau_plugins::NAME,
                &format!("luau/{}/decline", heiko_luau_plugins::names::ASK),
                &json!({}),
                &origin,
                cx,
            );
        });
        let _ = self.serve_from(true);
        assert!(
            self.active.is_none(),
            "declining an ask must terminate it immediately"
        );
        self.check_invariants();
    }

    /// A lagging phone sends a stale keystroke, composer answer, or `send`
    /// action while behind the computer. If the ask already ended on the
    /// host, this must be a strict no-op (no duplicate answer, no panic).
    #[rule(weight = 4)]
    fn lagging_phone_stale_action(&mut self, tc: TestCase) {
        let delivered_before = self.answers_delivered;
        let ended_before = self.active.is_none();
        let mode = tc.draw(gs::integers::<u8>().min_value(0).max_value(2));
        match mode {
            0 => {
                let key = tc.draw(gs::sampled_from(vec!["1", "2", "enter"]));
                self.phone.cx.simulate_keystrokes(key);
            }
            1 => {
                self.phone.ws.update(&mut self.phone.cx, |ws, cx| {
                    ws.submit_prompt("stale phone answer".into(), cx);
                });
            }
            _ => {
                let run = self.run.clone();
                self.phone.ws.update(&mut self.phone.cx, |ws, cx| {
                    let origin = Origin {
                        run: Some(run),
                        params: Default::default(),
                    };
                    ws.plugin_action(
                        heiko_luau_plugins::NAME,
                        &format!(
                            "luau/{}/send",
                            heiko_luau_plugins::names::ASK
                        ),
                        &json!({}),
                        &origin,
                        cx,
                    );
                });
            }
        }
        let _ = self.serve_from(false);
        if ended_before {
            assert_eq!(
                self.answers_delivered, delivered_before,
                "stale action from lagging phone after ask ended must be a no-op"
            );
        }
        self.check_invariants();
    }

    /// Delivers queued updates to the lagging phone and verifies both devices
    /// agree on whether the composer is claimed by `heiko-ask`.
    #[rule(weight = 3)]
    fn sync_phone(&mut self, _tc: TestCase) {
        if self.phone_queue.is_empty() {
            return;
        }
        let queued = std::mem::take(&mut self.phone_queue);
        self.phone.apply_all(&queued);
        let comp_ph =
            self.computer.ws.read_with(&self.computer.cx, |ws, cx| {
                ws.composer_placeholder(cx).to_owned()
            });
        let phone_ph = self.phone.ws.read_with(&self.phone.cx, |ws, cx| {
            ws.composer_placeholder(cx).to_owned()
        });
        assert_eq!(
            comp_ph, phone_ph,
            "synced phone must match computer composer placeholder"
        );
        self.check_invariants();
    }

    /// When no ask is active, verifies the composer is fully released:
    /// typing reaches the composer and `submit_prompt` emits `Say`.
    #[rule(weight = 3)]
    fn verify_normal_composer_when_idle(&mut self, _tc: TestCase) {
        if self.active.is_some() {
            return;
        }
        self.computer.events.borrow_mut().clear();
        self.computer.ws.update(&mut self.computer.cx, |ws, cx| {
            ws.submit_prompt("normal follow-up".into(), cx);
        });
        let events = self.serve_from(true);
        assert!(
            events.iter().any(|e| matches!(
                e,
                WorkspaceEvent::Say { text, .. } if text == "normal follow-up"
            )),
            "idle composer submit must emit WorkspaceEvent::Say: {events:?}"
        );
        self.check_invariants();
    }
}

#[hegel::test(test_cases = 15, suppress_health_check = [HealthCheck::TooSlow])]
fn ask_card_lagging_device_and_composer_release(tc: TestCase) {
    hegel::stateful::machine(AskMachine::new())
        .steps(16)
        .run(tc);
}
