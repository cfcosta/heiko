//! A plugin's actor (ADR 0056): one model, one message a step. A hook
//! awaits a command and goes on in a later step with its answer; what
//! another message changes meanwhile is the model the hook sees; a step
//! that fails keeps nothing of what it changed; a view draws from a
//! frozen copy and waits on nothing.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::collections::BTreeMap;

use heiko_luau_plugins::TestResult;
use heiko_luau_plugins_host::runtime::{Files, load};
use heiko_testing::block_on_io;
use tokio_util::sync::CancellationToken;

/// A goal-like plugin: a check that awaits the decider, a pause, and a view.
const PLUGIN: &str = r#"
local heiko = require("heiko")
local cmd = heiko.cmd
return heiko.plugin({
  uses = { decide = true, store = true },
  before_stop = function(stop, model, env)
    model.checks = (model.checks or 0) + 1
    heiko.log("checking at " .. tostring(env.at))
    local answers, cost = heiko.await(cmd.decide.ask({ questions = { met = "?" } }))
    if model.paused then
      return "paused"
    end
    model.met = answers.met
    heiko.give(cmd.store.put("cost", cost))
    return "checked"
  end,
  actions = {
    pause = function(_, model) model.paused = true end,
    broken = function(_, model)
      model.paused = "half"
      error("it broke")
    end,
    own = function()
      coroutine.yield(1)
    end,
    many = function()
      return heiko.all({ cmd.store.get("a"), cmd.store.get("b") })
    end,
  },
  view = function(model)
    return { status = { text = tostring(model.checks) } }
  end,
})
"#;

fn only(tests: &str) -> TestResult {
    let files = Files {
        source: PLUGIN.into(),
        tests: BTreeMap::from([("actors".to_owned(), tests.to_owned())]),
        ..Files::named("actors")
    };
    let loaded = block_on_io(load("actors", files)).unwrap();
    let mut results = block_on_io(loaded.test(CancellationToken::new()));
    assert_eq!(results.len(), 1, "{results:?}");
    results.remove(0)
}

fn passes(tests: &str) {
    let result = only(tests);
    assert!(result.passed, "{:?}", result.error);
}

const HEAD: &str = r#"
local heiko = require("heiko")
local t = heiko.test
local plugin = require("plugin")
"#;

/// A hook awaits its command, and ends with the answer in a later step,
/// its log, its given command and its model changed.
#[test]
fn a_hook_awaits_a_command_and_ends_with_its_answer() {
    passes(&format!(
        r#"{HEAD}
t.case("awaits", function()
  local actor = heiko._actor(plugin, {{}})
  local step = actor.deliver({{ kind = "call", id = "h1", path = {{ "before_stop" }}, input = {{}}, env = {{ at = 7 }} }})
  t.equal(step.waits.h1.op, "decide")
  t.equal(step.changed, true)
  t.equal(step.logs, {{ "checking at 7" }})
  t.equal(step.ended.h1, nil)
  step = actor.deliver({{ kind = "answer", id = "h1", ok = true, values = {{ {{ met = 0.9 }}, 0.25 }} }})
  t.equal(step.ended.h1, {{ value = "checked" }})
  t.equal(step.given, {{ {{ op = "store_put", args = {{ key = "cost", value = 0.25 }} }} }})
  t.equal(actor.model, {{ checks = 1, met = 0.9 }})
  t.equal(actor.waiting(), {{}})
end)
"#
    ));
}

/// An action that comes while a hook awaits changes the one model, and
/// the hook sees it once it goes on: nothing is written over.
#[test]
fn an_action_meanwhile_is_the_model_the_hook_goes_on_with() {
    passes(&format!(
        r#"{HEAD}
t.case("pause meanwhile", function()
  local actor = heiko._actor(plugin, {{}})
  actor.deliver({{ kind = "call", id = "h1", path = {{ "before_stop" }}, input = {{}} }})
  local paused = actor.deliver({{ kind = "call", id = "a1", path = {{ "actions", "pause" }}, input = {{}} }})
  t.equal(paused.ended.a1, {{ value = json.null }})
  local step = actor.deliver({{ kind = "answer", id = "h1", ok = true, values = {{ {{ met = 0.9 }}, 0 }} }})
  t.equal(step.ended.h1, {{ value = "paused" }})
  t.equal(actor.model, {{ checks = 1, paused = true }})
end)
"#
    ));
}

/// A step that fails keeps nothing of what it changed, in the same table
/// the hooks under way hold, and gives none of its commands.
#[test]
fn a_failed_step_keeps_nothing() {
    passes(&format!(
        r#"{HEAD}
t.case("broken", function()
  local actor = heiko._actor(plugin, {{}})
  local held = actor.model
  actor.deliver({{ kind = "call", id = "h1", path = {{ "before_stop" }}, input = {{}} }})
  local step = actor.deliver({{ kind = "call", id = "a1", path = {{ "actions", "broken" }}, input = {{}} }})
  t.equal(string.find(step.ended.a1.error, "it broke") ~= nil, true, step.ended.a1.error)
  t.equal(step.changed, false)
  t.equal(actor.model == held, true, "the same table")
  t.equal(held.paused, nil)
  step = actor.deliver({{ kind = "answer", id = "h1", ok = true, values = {{ {{ met = 1 }}, 0 }} }})
  t.equal(step.ended.h1, {{ value = "checked" }})
end)
"#
    ));
}

/// A failed answer raises where the hook awaits, and a cancel too; a
/// hook that yields on its own is an error, not an await.
#[test]
fn failures_reach_the_hook_where_it_awaits() {
    passes(&format!(
        r#"{HEAD}
t.case("failures", function()
  local actor = heiko._actor(plugin, {{}})
  actor.deliver({{ kind = "call", id = "h1", path = {{ "before_stop" }}, input = {{}} }})
  local step = actor.deliver({{ kind = "answer", id = "h1", ok = false, error = "no key" }})
  t.equal(string.find(step.ended.h1.error, "no key") ~= nil, true, step.ended.h1.error)
  t.equal(actor.model.checks, 1, "what the earlier step changed stays")
  actor.deliver({{ kind = "call", id = "h2", path = {{ "before_stop" }}, input = {{}} }})
  step = actor.deliver({{ kind = "cancel", id = "h2", why = "the run ended" }})
  t.equal(string.find(step.ended.h2.error, "the run ended") ~= nil, true)
  step = actor.deliver({{ kind = "call", id = "o", path = {{ "actions", "own" }}, input = {{}} }})
  t.equal(step.ended.o, {{ error = "a hook yields only through heiko.await" }})
  step = actor.deliver({{ kind = "call", id = "m", path = {{ "actions", "many" }}, input = {{}} }})
  t.equal(step.waits.m.op, "all")
  t.equal(#step.waits.m.args, 2)
  step = actor.deliver({{ kind = "answer", id = "m", ok = true, values = {{ {{ {{ ok = true, values = {{ 1 }} }}, {{ ok = true, values = {{ 2 }} }} }} }} }})
  t.equal(step.ended.m.value[2].values, {{ 2 }})
  step = actor.deliver({{ kind = "call", id = "x", path = {{ "nothing" }}, input = {{}} }})
  t.equal(step.ended.x, {{ value = json.null }})
end)
"#
    ));
}

/// A view draws from a frozen copy: it can neither change the model nor
/// await.
#[test]
fn a_view_draws_from_a_frozen_copy() {
    passes(&format!(
        r#"{HEAD}
t.case("view", function()
  local actor = heiko._actor(plugin, {{ checks = 3 }})
  t.equal(actor.draw({{ "view" }}), {{ status = {{ text = "3" }} }})
  local sneaky = heiko._actor({{ view = function(model) model.checks = 9 end }}, {{ checks = 3 }})
  t.equal(pcall(sneaky.draw, {{ "view" }}), false)
  t.equal(sneaky.model.checks, 3)
  local waits = heiko._actor({{ view = function() return heiko.await(heiko.cmd.transcript()) end }}, {{}})
  local ok, why = pcall(waits.draw, {{ "view" }})
  t.equal(ok, false)
  t.equal(string.find(why, "not a view") ~= nil, true, why)
end)
"#
    ));
}

mod host {
    //! The host's actor: the same steps, in a VM of its own that reaches
    //! nothing, has no clock, and fails a step past its limit.

    use std::time::Duration;

    use heiko_luau_plugins_host::{
        actor::{Actor, Ended, Message},
        runtime::Files,
    };
    use serde_json::{Value, json};

    fn actor(source: &str) -> Actor {
        let files = Files {
            source: source.into(),
            ..Files::named("actors")
        };
        Actor::new(&files.modules().unwrap(), "plugin", &json!({})).unwrap()
    }

    fn call(id: &str, path: &[&str]) -> Message {
        Message::Call {
            id: id.into(),
            path: path.iter().map(|key| (*key).to_owned()).collect(),
            input: json!({}),
            env: json!({ "at": 1 }),
        }
    }

    const LIMIT: Duration = Duration::from_secs(2);

    /// A hook awaits the decider in one step and ends in the next with its
    /// answer; a Pause between them is what it goes on with.
    #[test]
    fn a_hook_awaits_and_goes_on_with_the_model_as_it_is() {
        let actor = actor(super::PLUGIN);
        let step = actor.deliver(&call("h1", &["before_stop"]), LIMIT).unwrap();
        assert_eq!(step.waits["h1"].op, "decide");
        assert_eq!(step.logs, ["checking at 1"]);
        assert!(step.changed);
        actor
            .deliver(&call("a1", &["actions", "pause"]), LIMIT)
            .unwrap();
        let step = actor
            .deliver(
                &Message::Answer {
                    id: "h1".into(),
                    ok: true,
                    values: vec![json!({ "met": 0.9 }), json!(0)],
                    error: None,
                },
                LIMIT,
            )
            .unwrap();
        assert_eq!(
            step.ended["h1"],
            Ended::Value {
                value: json!("paused")
            }
        );
        assert_eq!(
            actor.model().unwrap(),
            json!({ "checks": 1, "paused": true })
        );
        assert!(actor.waiting().unwrap().is_empty());
        assert_eq!(
            actor
                .draw(&["view".to_owned()], None, &Value::Null, LIMIT)
                .unwrap(),
            json!({ "status": { "text": "1" } })
        );
    }

    /// A view hands back the model's lists as lists, empty ones too: what
    /// it draws from is a copy of the model, which keeps each list's
    /// mark, so its JSON has `[]` where the model has `[]`.
    #[hegel::test(test_cases = 50)]
    fn a_view_hands_back_the_models_lists_as_lists(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let lists: Vec<Vec<i64>> = tc.draw(
            gs::vecs(
                gs::vecs(gs::integers::<i64>().min_value(0).max_value(9))
                    .max_size(2),
            )
            .min_size(1)
            .max_size(3),
        );
        let model = json!({ "lists": lists, "nested": { "empty": [] } });
        let files = Files {
            source: r#"
local heiko = require("heiko")
return heiko.plugin({
  view = function(model) return { lists = model.lists, nested = model.nested } end,
})
"#
            .into(),
            ..Files::named("actors")
        };
        let actor =
            Actor::new(&files.modules().unwrap(), "plugin", &model).unwrap();
        let drawn = actor
            .draw(&["view".to_owned()], None, &Value::Null, LIMIT)
            .unwrap();
        assert_eq!(drawn, model);
    }

    /// The case found: a view that handed back an empty list of its model
    /// drew `{}`.
    #[test]
    fn an_empty_list_a_view_hands_back_is_a_list() {
        let files = Files {
            source: r#"
local heiko = require("heiko")
return heiko.plugin({ view = function(model) return model.items end })
"#
            .into(),
            ..Files::named("actors")
        };
        let actor = Actor::new(
            &files.modules().unwrap(),
            "plugin",
            &json!({ "items": [] }),
        )
        .unwrap();
        let drawn = actor
            .draw(&["view".to_owned()], None, &Value::Null, LIMIT)
            .unwrap();
        assert_eq!(drawn, json!([]));
    }

    /// A step has no clock nor randomness, and one that runs past its
    /// limit fails, keeping nothing.
    #[test]
    fn a_step_is_deterministic_and_bounded() {
        let actor = actor(
            r#"
local heiko = require("heiko")
return heiko.plugin({
  actions = {
    clock = function() return os.time() end,
    dice = function() return math.random() end,
    spin = function(_, model) model.spun = true while true do end end,
  },
})
"#,
        );
        for name in ["clock", "dice"] {
            let step = actor
                .deliver(&call(name, &["actions", name]), LIMIT)
                .unwrap();
            assert!(
                matches!(&step.ended[name], Ended::Error { .. }),
                "{name}: {:?}",
                step.ended
            );
        }
        let step = actor
            .deliver(
                &call("spin", &["actions", "spin"]),
                Duration::from_millis(50),
            )
            .unwrap();
        let Ended::Error { error } = &step.ended["spin"] else {
            panic!("{:?}", step.ended);
        };
        assert!(error.contains("it ran past its 50 ms"), "{error}");
        assert!(!step.changed);
        assert_eq!(actor.model().unwrap(), json!({}));
    }
}

mod mailbox {
    //! A mailbox on the host's own reaches: a hook awaits the decider outside it,
    //! an action taken meanwhile is the model the hook goes on with, and
    //! what a step gives goes into the store with it.

    use std::{sync::Arc, time::Duration};

    use async_trait::async_trait;
    use heiko_decide::{DecideError, Decider, Request, Response};
    use heiko_luau_plugins_host::{
        actor::{Actor, Ended},
        mailbox::{KeepNothing, Mailbox},
        runtime::{Context, Executor, Files, Reach, StoreRef, load},
        store::{Fuse, Kv},
    };
    use heiko_testing::block_on_io;
    use serde_json::json;
    use tokio::sync::{Mutex, Notify};
    use tokio_util::sync::CancellationToken;

    const CHECKS: &str = r#"
local heiko = require("heiko")
local cmd = heiko.cmd
return heiko.plugin({
  uses = { decide = true, store = true },
  before_stop = function(_, model)
    local answers = heiko.await(cmd.decide.ask({ questions = { done = { kind = "predicate", question = "Is it done?" } } }))
    local p = answers.done
    if model.paused then
      return "paused"
    end
    heiko.give(cmd.store.put("p", p))
    local kept = heiko.await(cmd.store.get("p"))
    return { p = p, kept = kept }
  end,
  actions = {
    pause = function(_, model) model.paused = true end,
    -- Keeps the CPU for a while, as a plugin written badly would.
    spin = function(_, model)
      local n = 0
      for i = 1, 20000000 do
        n = n + i % 7
      end
      model.spun = n
    end,
  },
})
"#;

    /// A decider that answers 0.75 once let go, and says when it is asked.
    struct Held {
        asked: Notify,
        go: Notify,
        held: Mutex<bool>,
    }

    #[async_trait]
    impl Decider for Held {
        async fn ask(
            &self,
            request: &Request,
        ) -> Result<Response, DecideError> {
            if *self.held.lock().await {
                self.asked.notify_one();
                self.go.notified().await;
            }
            let answers = request
                .questions
                .keys()
                .map(|id| {
                    (
                        id.clone(),
                        heiko_decide::Answer::Predicate { predicate: 0.75 },
                    )
                })
                .collect();
            Ok(heiko_decide::fake::response(answers, request))
        }
    }

    struct WithDecider(Arc<Held>);

    #[async_trait]
    impl Reach for WithDecider {
        fn decide(&self) -> Option<Arc<dyn Decider>> {
            Some(self.0.clone())
        }
    }

    const LIMIT: Duration = Duration::from_secs(2);

    async fn set_up(
        held: bool,
    ) -> (Arc<Mailbox>, Arc<Executor>, Arc<Kv>, Arc<Held>) {
        let files = Files {
            source: CHECKS.into(),
            ..Files::named("checks")
        };
        let modules = files.modules().unwrap();
        let loaded = load("checks", files).await.unwrap();
        let kv = Arc::new(Kv::memory(Fuse::never()).await.unwrap());
        let context = Context {
            store: Some(StoreRef(kv.clone())),
            ..Context::default()
        };
        let decide = Arc::new(Held {
            asked: Notify::new(),
            go: Notify::new(),
            held: Mutex::new(held),
        });
        let executor = Arc::new(Executor::new(
            &loaded,
            &context,
            Arc::new(WithDecider(decide.clone())),
        ));
        let actor = Actor::new(&modules, "plugin", &json!({})).unwrap();
        (
            Arc::new(Mailbox::new(actor, Arc::new(KeepNothing))),
            executor,
            kv,
            decide,
        )
    }

    fn path(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|key| (*key).to_owned()).collect()
    }

    /// The check awaits the decider; a Pause pressed meanwhile is taken at once
    /// and kept, and the check, going on, sees it.
    #[test]
    fn an_action_while_a_hook_awaits_is_taken_and_kept() {
        block_on_io(async {
            let (mailbox, executor, _, decide) = set_up(true).await;
            let check = {
                let (mailbox, executor) = (mailbox.clone(), executor.clone());
                tokio::spawn(async move {
                    mailbox
                        .call(
                            path(&["before_stop"]),
                            json!({}),
                            json!({}),
                            &executor,
                            LIMIT,
                            &CancellationToken::new(),
                            None,
                        )
                        .await
                })
            };
            decide.asked.notified().await;
            let paused = mailbox
                .call(
                    path(&["actions", "pause"]),
                    json!({}),
                    json!({}),
                    &executor,
                    LIMIT,
                    &CancellationToken::new(),
                    None,
                )
                .await;
            assert_eq!(paused, Ended::Value { value: json!(null) });
            decide.go.notify_one();
            assert_eq!(
                check.await.unwrap(),
                Ended::Value {
                    value: json!("paused")
                }
            );
            assert_eq!(
                mailbox.model().await.unwrap(),
                json!({ "paused": true })
            );
        });
    }

    /// What a step gives is in the store before the hook's next await
    /// reads it.
    #[test]
    fn what_a_step_gives_is_kept_before_the_next() {
        block_on_io(async {
            let (mailbox, executor, kv, _) = set_up(false).await;
            let ended = mailbox
                .call(
                    path(&["before_stop"]),
                    json!({}),
                    json!({}),
                    &executor,
                    LIMIT,
                    &CancellationToken::new(),
                    None,
                )
                .await;
            assert_eq!(
                ended,
                Ended::Value {
                    value: json!({
                        "p": { "probability": 0.75 },
                        "kept": { "probability": 0.75 },
                    })
                }
            );
            assert_eq!(
                kv.everything().await.unwrap()["p"],
                json!({ "probability": 0.75 })
            );
        });
    }

    /// A call cancelled while its hook awaits ends it there, with why.
    #[test]
    fn a_cancel_reaches_the_hook_where_it_awaits() {
        block_on_io(async {
            let (mailbox, executor, _, _) = set_up(true).await;
            let cancel = CancellationToken::new();
            cancel.cancel();
            let ended = mailbox
                .call(
                    path(&["before_stop"]),
                    json!({}),
                    json!({}),
                    &executor,
                    LIMIT,
                    &cancel,
                    None,
                )
                .await;
            let Ended::Error { error } = ended else {
                panic!("{ended:?}");
            };
            assert!(error.contains("it was cancelled"), "{error}");
        });
    }

    /// What a mailbox took, and its model when it was last quiet.
    #[derive(Default)]
    struct Journal {
        log: std::sync::Mutex<Vec<heiko_luau_plugins_host::actor::Message>>,
        quiet: std::sync::Mutex<Option<serde_json::Value>>,
    }

    #[async_trait]
    impl heiko_luau_plugins_host::mailbox::Keep for Journal {
        async fn taken(
            &self,
            message: &heiko_luau_plugins_host::actor::Message,
        ) {
            self.log.lock().unwrap().push(message.clone());
        }
        async fn quiet(&self, model: &serde_json::Value) {
            *self.quiet.lock().unwrap() = Some(model.clone());
            self.log.lock().unwrap().clear();
        }
    }

    /// The run stops while the check awaits the decider, after a Pause was taken.
    /// Made again from its journal, the mailbox has the check under way,
    /// awaiting the decider as it did, and the Pause in its model; going on, the
    /// check ends as it would have.
    #[test]
    fn a_hook_under_way_comes_back_from_the_journal() {
        block_on_io(async {
            let files = Files {
                source: CHECKS.into(),
                ..Files::named("checks")
            };
            let modules = files.modules().unwrap();
            let (_, executor, _, decide) = set_up(true).await;
            let journal = Arc::new(Journal::default());
            let actor = Actor::new(&modules, "plugin", &json!({})).unwrap();
            let mailbox = Arc::new(Mailbox::new(actor, journal.clone()));
            let check = {
                let (mailbox, executor) = (mailbox.clone(), executor.clone());
                tokio::spawn(async move {
                    mailbox
                        .call(
                            path(&["before_stop"]),
                            json!({}),
                            json!({}),
                            &executor,
                            LIMIT,
                            &CancellationToken::new(),
                            None,
                        )
                        .await
                })
            };
            decide.asked.notified().await;
            mailbox
                .call(
                    path(&["actions", "pause"]),
                    json!({}),
                    json!({}),
                    &executor,
                    LIMIT,
                    &CancellationToken::new(),
                    None,
                )
                .await;
            // The restart: the check's call and its mailbox are gone.
            check.abort();
            drop(mailbox);
            let log = journal.log.lock().unwrap().clone();
            assert_eq!(log.len(), 2, "{log:?}");
            let quiet =
                journal.quiet.lock().unwrap().clone().unwrap_or(json!({}));
            let actor = Actor::new(&modules, "plugin", &quiet).unwrap();
            let again =
                Mailbox::replayed(actor, &log, Arc::new(KeepNothing), LIMIT)
                    .unwrap();
            let waiting = again.waiting().await.unwrap();
            assert_eq!(waiting.keys().collect::<Vec<_>>(), ["h1"]);
            assert_eq!(waiting["h1"].op, "decide");
            assert_eq!(again.model().await.unwrap(), json!({ "paused": true }));
            decide.go.notify_one();
            let (_, free, _, _) = set_up(false).await;
            assert_eq!(
                again
                    .resume("h1", &free, LIMIT, &CancellationToken::new())
                    .await,
                Ended::Value {
                    value: json!("paused")
                }
            );
            assert!(again.waiting().await.unwrap().is_empty());
        });
    }

    /// A step that keeps the CPU does not keep the runtime (ADR 0028):
    /// on a runtime of one thread, a task that asks to be woken every
    /// two milliseconds still is while the VM spins.
    #[test]
    fn a_step_that_spins_leaves_the_runtime_free() {
        use std::{
            sync::atomic::{AtomicBool, Ordering},
            time::Instant,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (mailbox, executor, _, _) = set_up(false).await;
            let done = Arc::new(AtomicBool::new(false));
            let ticker = {
                let done = done.clone();
                tokio::spawn(async move {
                    let mut worst = Duration::ZERO;
                    while !done.load(Ordering::SeqCst) {
                        let asked = Instant::now();
                        tokio::time::sleep(Duration::from_millis(2)).await;
                        worst = worst.max(asked.elapsed());
                    }
                    worst
                })
            };
            let started = Instant::now();
            let spun = mailbox
                .call(
                    path(&["actions", "spin"]),
                    json!({}),
                    json!({}),
                    &executor,
                    // Time enough on a machine busy with other tests.
                    Duration::from_secs(60),
                    &CancellationToken::new(),
                    None,
                )
                .await;
            let took = started.elapsed();
            done.store(true, Ordering::SeqCst);
            let worst = ticker.await.unwrap();
            assert!(matches!(spun, Ended::Value { .. }), "{spun:?}");
            assert!(
                took > Duration::from_millis(40),
                "the step was too short to tell: {took:?}"
            );
            assert!(
                worst < took / 2,
                "a wake came {worst:?} late while the step took {took:?}"
            );
        });
    }

    /// Hooks that await the decider, which never answers, beside an action: what
    /// a hook is under way with is only what a test gives it.
    const WAITS: &str = r#"
local heiko = require("heiko")
local cmd = heiko.cmd
return heiko.plugin({
  uses = { decide = true, store = true },
  before_stop = function(stop, model)
    model.started = (model.started or 0) + 1
    local first = heiko.await(cmd.decide.ask({ questions = { first = { kind = "predicate", question = "first?" } } }))
    model.got = model.got or {}
    table.insert(model.got, { stop.n, first })
    if stop.twice then
      local second = heiko.await(cmd.decide.ask({ questions = { second = { kind = "predicate", question = "second?" } } }))
      table.insert(model.got, { stop.n, second })
    end
    return first
  end,
  actions = {
    bump = function(input, model)
      model.bumps = (model.bumps or 0) + input.by
    end,
    -- Its write cannot be carried out here (no store), so its step is
    -- rolled back.
    bump_and_keep = function(input, model)
      model.bumps = (model.bumps or 0) + input.by
      heiko.give(cmd.store.put("bumps", tostring(model.bumps)))
    end,
  },
})
"#;

    /// What a test does to a live mailbox, in order.
    #[derive(Debug, Clone)]
    #[allow(dead_code, reason = "kept for regression test sequences")]
    enum Op {
        /// Starts the hook, which then awaits the decider; `twice` awaits again.
        Start { n: i64, twice: bool },
        /// Takes an action, which ends in its one step.
        Bump { by: i64 },
        /// Takes an action whose write is not carried out.
        BumpNotGiven { by: i64 },
        /// Answers one of the hooks under way, or fails its await.
        Answer { pick: usize, ok: bool, value: i64 },
        /// Cancels one of the calls made, under way or not.
        Cancel { pick: usize },
    }

    /// Stateful Hegel model of a mailbox and its replay journal: after every
    /// rule (starting a hook, running a bump action, answering an awaiting
    /// hook, or cancelling a live hook), replaying the journal from its last
    /// quiet model must yield the exact same live model and waiting commands.
    struct MailboxReplayMachine {
        runtime: tokio::runtime::Runtime,
        modules: std::collections::BTreeMap<
            String,
            heiko_codemode::modules::Definition,
        >,
        decide: Arc<Held>,
        executor: Arc<Executor>,
        journal: Arc<Journal>,
        mailbox: Arc<Mailbox>,
        calls: Vec<Option<(tokio::task::JoinHandle<()>, CancellationToken)>>,
    }

    impl MailboxReplayMachine {
        fn new() -> Self {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let files = Files {
                source: WAITS.into(),
                ..Files::named("waits")
            };
            let modules = files.modules().unwrap();
            let loaded = runtime.block_on(load("waits", files)).unwrap();
            let decide = Arc::new(Held {
                asked: Notify::new(),
                go: Notify::new(),
                held: Mutex::new(true),
            });
            let executor = Arc::new(Executor::new(
                &loaded,
                &Context::default(),
                Arc::new(WithDecider(decide.clone())),
            ));
            let journal = Arc::new(Journal::default());
            let actor = Actor::new(&modules, "plugin", &json!({})).unwrap();
            let mailbox = Arc::new(Mailbox::new(actor, journal.clone()));
            Self {
                runtime,
                modules,
                decide,
                executor,
                journal,
                mailbox,
                calls: Vec::new(),
            }
        }
    }

    impl Drop for MailboxReplayMachine {
        fn drop(&mut self) {
            for (call, _) in self.calls.drain(..).flatten() {
                call.abort();
            }
        }
    }

    #[hegel::state_machine]
    impl MailboxReplayMachine {
        #[rule]
        fn start_hook(&mut self, tc: hegel::TestCase) {
            use hegel::generators as gs;
            let n = tc.draw(gs::integers::<i64>().min_value(-3).max_value(3));
            let twice = tc.draw(gs::booleans());
            let cancel = CancellationToken::new();
            let (mailbox, executor, token) =
                (self.mailbox.clone(), self.executor.clone(), cancel.clone());
            let call = self.runtime.spawn(async move {
                let _ = mailbox
                    .call(
                        path(&["before_stop"]),
                        json!({ "n": n, "twice": twice }),
                        json!({}),
                        &executor,
                        LIMIT,
                        &token,
                        None,
                    )
                    .await;
            });
            self.runtime.block_on(self.decide.asked.notified());
            self.calls.push(Some((call, cancel)));
        }

        #[rule]
        fn bump_action(&mut self, tc: hegel::TestCase) {
            use hegel::generators as gs;
            let by = tc.draw(gs::integers::<i64>().min_value(-3).max_value(3));
            self.runtime.block_on(async {
                self.mailbox
                    .call(
                        path(&["actions", "bump"]),
                        json!({ "by": by }),
                        json!({}),
                        &self.executor,
                        LIMIT,
                        &CancellationToken::new(),
                        None,
                    )
                    .await;
            });
        }

        /// An action whose write is not carried out: its step is rolled
        /// back live, and must not come back in a replay.
        #[rule]
        fn bump_not_given(&mut self, tc: hegel::TestCase) {
            use hegel::generators as gs;
            let by = tc.draw(gs::integers::<i64>().min_value(1).max_value(3));
            let ended = self.runtime.block_on(async {
                self.mailbox
                    .call(
                        path(&["actions", "bump_and_keep"]),
                        json!({ "by": by }),
                        json!({}),
                        &self.executor,
                        LIMIT,
                        &CancellationToken::new(),
                        None,
                    )
                    .await
            });
            assert!(matches!(ended, Ended::Error { .. }), "{ended:?}");
        }

        #[rule]
        fn answer_waiting(&mut self, tc: hegel::TestCase) {
            use hegel::generators as gs;
            use heiko_luau_plugins_host::actor::Answer;
            let waiting =
                self.runtime.block_on(self.mailbox.waiting()).unwrap();
            tc.assume(!waiting.is_empty());
            let ids: Vec<String> = waiting.keys().cloned().collect();
            let id = tc.draw(gs::sampled_from(ids));
            let ok = tc.draw(gs::booleans());
            let value =
                tc.draw(gs::integers::<i64>().min_value(-3).max_value(3));
            let answer = if ok {
                Answer::of(json!({ "probability": value }))
            } else {
                Answer::failed("no answer")
            };
            self.runtime
                .block_on(self.mailbox.answer(
                    &id,
                    answer,
                    &self.executor,
                    LIMIT,
                ))
                .unwrap();
        }

        #[rule]
        fn cancel_live(&mut self, tc: hegel::TestCase) {
            use hegel::generators as gs;
            let active: Vec<usize> = self
                .calls
                .iter()
                .enumerate()
                .filter_map(|(i, slot)| slot.as_ref().map(|_| i))
                .collect();
            tc.assume(!active.is_empty());
            let idx = tc.draw(gs::sampled_from(active));
            if let Some((call, cancel)) = self.calls[idx].take() {
                cancel.cancel();
                self.runtime.block_on(call).unwrap();
            }
        }

        #[invariant(always_run)]
        fn replay_matches_live(&self, _tc: hegel::TestCase) {
            let log = self.journal.log.lock().unwrap().clone();
            let quiet = self
                .journal
                .quiet
                .lock()
                .unwrap()
                .clone()
                .unwrap_or(json!({}));
            let actor = Actor::new(&self.modules, "plugin", &quiet).unwrap();
            let again =
                Mailbox::replayed(actor, &log, Arc::new(KeepNothing), LIMIT)
                    .unwrap();
            self.runtime.block_on(async {
                assert_eq!(
                    again.model().await.unwrap(),
                    self.mailbox.model().await.unwrap(),
                    "the model, from {quiet} and {log:?}"
                );
                assert_eq!(
                    again.waiting().await.unwrap(),
                    self.mailbox.waiting().await.unwrap(),
                    "the hooks under way, from {quiet} and {log:?}"
                );
            });
        }
    }

    /// A mailbox made again from what its journal kept, the model when
    /// it was last quiet and the messages taken since, has the live
    /// mailbox's model and its hooks under way, awaiting the same
    /// commands, after any run of hooks started, answered, failed and
    /// cancelled, with actions between.
    #[hegel::test(test_cases = 20)]
    fn replaying_a_mailbox_gives_the_live_state(tc: hegel::TestCase) {
        hegel::stateful::machine(MailboxReplayMachine::new())
            .steps(8)
            .run(tc);
    }

    /// Nightly twin of [`replaying_a_mailbox_gives_the_live_state`].
    #[hegel::test(profile = "nightly_slow")]
    #[ignore = "nightly"]
    fn replaying_a_mailbox_gives_the_live_state_nightly(tc: hegel::TestCase) {
        hegel::stateful::machine(MailboxReplayMachine::new())
            .steps(16)
            .run(tc);
    }

    /// The case found: an action whose write failed was rolled back live
    /// but kept in the journal, so a replay counted its bump.
    #[test]
    fn a_rolled_back_step_is_not_replayed() {
        replays_as_it_went(vec![
            Op::Start { n: 0, twice: false },
            Op::BumpNotGiven { by: 2 },
        ]);
    }

    /// A cancel that comes after its hook ended, failed by an answer from
    /// outside, is refused and changes nothing: it is not in the journal,
    /// whose replay would refuse it too and not come back at all.
    #[test]
    fn a_cancel_after_its_hook_ended_is_not_replayed() {
        replays_as_it_went(vec![
            Op::Start { n: 0, twice: false },
            Op::Answer {
                pick: 0,
                ok: false,
                value: 0,
            },
            Op::Cancel { pick: 0 },
        ]);
    }

    /// Does `ops` to a live mailbox, and after each makes it again from
    /// its journal: the same model and the same hooks under way.
    fn replays_as_it_went(ops: Vec<Op>) {
        use heiko_luau_plugins_host::actor::Answer;
        block_on_io(async {
            let files = Files {
                source: WAITS.into(),
                ..Files::named("waits")
            };
            let modules = files.modules().unwrap();
            let loaded = load("waits", files).await.unwrap();
            let decide = Arc::new(Held {
                asked: Notify::new(),
                go: Notify::new(),
                held: Mutex::new(true),
            });
            let executor = Arc::new(Executor::new(
                &loaded,
                &Context::default(),
                Arc::new(WithDecider(decide.clone())),
            ));
            let journal = Arc::new(Journal::default());
            let actor = Actor::new(&modules, "plugin", &json!({})).unwrap();
            let mailbox = Arc::new(Mailbox::new(actor, journal.clone()));
            let mut calls = Vec::new();
            for op in ops {
                match op {
                    Op::Start { n, twice } => {
                        let cancel = CancellationToken::new();
                        let (mailbox, executor, token) =
                            (mailbox.clone(), executor.clone(), cancel.clone());
                        let call = tokio::spawn(async move {
                            mailbox
                                .call(
                                    path(&["before_stop"]),
                                    json!({ "n": n, "twice": twice }),
                                    json!({}),
                                    &executor,
                                    LIMIT,
                                    &token,
                                    None,
                                )
                                .await
                        });
                        decide.asked.notified().await;
                        calls.push(Some((call, cancel)));
                    }
                    Op::Bump { by } => {
                        mailbox
                            .call(
                                path(&["actions", "bump"]),
                                json!({ "by": by }),
                                json!({}),
                                &executor,
                                LIMIT,
                                &CancellationToken::new(),
                                None,
                            )
                            .await;
                    }
                    Op::BumpNotGiven { by } => {
                        mailbox
                            .call(
                                path(&["actions", "bump_and_keep"]),
                                json!({ "by": by }),
                                json!({}),
                                &executor,
                                LIMIT,
                                &CancellationToken::new(),
                                None,
                            )
                            .await;
                    }
                    Op::Answer { pick, ok, value } => {
                        let waiting = mailbox.waiting().await.unwrap();
                        let Some(id) = waiting.keys().nth(pick) else {
                            continue;
                        };
                        let answer = if ok {
                            Answer::of(json!({ "probability": value }))
                        } else {
                            Answer::failed("no answer")
                        };
                        mailbox
                            .answer(id, answer, &executor, LIMIT)
                            .await
                            .unwrap();
                    }
                    Op::Cancel { pick } => {
                        let Some(slot) = calls.get_mut(pick) else {
                            continue;
                        };
                        if let Some((call, cancel)) = slot.take() {
                            cancel.cancel();
                            call.await.unwrap();
                        }
                    }
                }
                let log = journal.log.lock().unwrap().clone();
                let quiet =
                    journal.quiet.lock().unwrap().clone().unwrap_or(json!({}));
                let actor = Actor::new(&modules, "plugin", &quiet).unwrap();
                let again = Mailbox::replayed(
                    actor,
                    &log,
                    Arc::new(KeepNothing),
                    LIMIT,
                )
                .unwrap();
                assert_eq!(
                    again.model().await.unwrap(),
                    mailbox.model().await.unwrap(),
                    "the model, from {quiet} and {log:?}"
                );
                assert_eq!(
                    again.waiting().await.unwrap(),
                    mailbox.waiting().await.unwrap(),
                    "the hooks under way, from {quiet} and {log:?}"
                );
            }
            for (call, _) in calls.into_iter().flatten() {
                call.abort();
            }
        });
    }

    /// Property: wrapping infinite loops in any number of nested `pcall`s
    /// never escapes the actor's CPU limit, and any model edits made
    /// before the timeout are rolled back cleanly.
    #[hegel::test(test_cases = 15)]
    fn pcall_loops_never_escape_actor_cpu_limit(tc: hegel::TestCase) {
        use std::time::{Duration, Instant};

        use hegel::generators as gs;
        use heiko_luau_plugins_host::actor::{Actor, Ended, Message};
        use serde_json::json;

        let depth = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
        let mutate_before = tc.draw(gs::booleans());
        let mut body = String::from("while true do end");
        for _ in 0..depth {
            body = format!("pcall(function() {body} end); while true do end");
        }
        let prefix = if mutate_before {
            "model.dirty = true\n"
        } else {
            ""
        };
        let source = format!(
            r#"
local heiko = require("heiko")
return heiko.plugin({{
  actions = {{
    spin = function(_, model)
      {prefix}
      {body}
    end,
  }},
}})
"#
        );
        let files = Files {
            source,
            ..Files::named("pcall-spin")
        };
        let modules = files.modules().unwrap();
        let initial = json!({ "safe": 1 });
        let actor = Actor::new(&modules, "plugin", &initial).unwrap();
        let started = Instant::now();
        let step = actor
            .deliver(
                &Message::Call {
                    id: "h0".into(),
                    path: vec!["actions".into(), "spin".into()],
                    input: json!({}),
                    env: json!({}),
                },
                Duration::from_millis(25),
            )
            .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "pcall escaped timeout: {:?}",
            started.elapsed()
        );
        assert!(
            matches!(step.ended.get("h0"), Some(Ended::Error { .. })),
            "expected timeout error, got {:?}",
            step.ended
        );
        assert_eq!(actor.model().unwrap(), initial);
    }

    /// Pin: `pcall` around an infinite loop cannot disable the CPU limit,
    /// and assigning a non-JSON value (a function) into `model` rolls back
    /// the step instead of corrupting the actor.
    #[test]
    fn pcall_cannot_disable_actor_timeout_and_non_json_model_rolls_back() {
        use std::time::Duration;

        use heiko_luau_plugins_host::actor::{Actor, Ended, Message};
        use serde_json::json;

        let source = r#"
local heiko = require("heiko")
return heiko.plugin({
  actions = {
    escape = function(_, model)
      model.corrupted = true
      pcall(function() while true do end end)
      while true do end
    end,
    bad_model = function(_, model)
      model.fn = function() end
      return "ok"
    end,
  },
})
"#;
        let files = Files {
            source: source.into(),
            ..Files::named("hardened")
        };
        let modules = files.modules().unwrap();
        let initial = json!({ "ok": 42 });
        let actor = Actor::new(&modules, "plugin", &initial).unwrap();

        let step = actor
            .deliver(
                &Message::Call {
                    id: "h0".into(),
                    path: vec!["actions".into(), "escape".into()],
                    input: json!({}),
                    env: json!({}),
                },
                Duration::from_millis(25),
            )
            .unwrap();
        assert!(matches!(step.ended.get("h0"), Some(Ended::Error { .. })));
        assert_eq!(actor.model().unwrap(), initial);

        let step = actor
            .deliver(
                &Message::Call {
                    id: "h1".into(),
                    path: vec!["actions".into(), "bad_model".into()],
                    input: json!({}),
                    env: json!({}),
                },
                Duration::from_secs(1),
            )
            .unwrap();
        assert!(matches!(step.ended.get("h1"), Some(Ended::Error { .. })));
        assert!(!step.changed);
        assert_eq!(actor.model().unwrap(), initial);
    }

    /// Property: job names containing path separators, dots, or NULs are
    /// always rejected at plugin load time.
    #[hegel::test(test_cases = 50)]
    fn job_names_never_allow_path_traversal(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let name: String = tc.draw(gs::text().max_size(24));
        let valid = heiko_luau_plugins_host::jobs::valid_name(&name);
        if valid {
            assert!(!name.is_empty());
            assert!(!name.contains(['/', '\\', '.', '\0']));
        } else {
            let escaped = serde_json::to_string(&name).unwrap();
            let source = format!(
                r#"
local heiko = require("heiko")
return heiko.plugin({{
  jobs = {{
    [{escaped}] = {{ every = 60, run = function() end }},
  }},
}})
"#
            );
            let files = Files {
                source,
                ..Files::named("bad-job")
            };
            assert!(
                block_on_io(load("bad-job", files)).is_err(),
                "invalid job name {name:?} must be rejected"
            );
        }
    }

    /// Property: `heiko.all` runs `n` non-store commands (like `decide`)
    /// concurrently without acquiring the plugin's KV store session lock (even
    /// when another task holds `kv.session().await`), and rejects over-limit
    /// fan-out or malformed args cleanly.
    #[hegel::test(test_cases = 15)]
    fn heiko_all_runs_non_store_commands_without_holding_store_lock(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;
        let count = tc.draw(gs::integers::<usize>().min_value(2).max_value(5));
        let source = format!(
            r#"
local heiko = require("heiko")
local cmd = heiko.cmd
return heiko.plugin({{
  uses = {{ decide = true, store = true }},
  actions = {{
    fan = function()
      local cmds = {{}}
      for i = 1, {count} do
        table.insert(cmds, cmd.decide.ask({{ questions = {{ q = {{ kind = "predicate", question = "q" .. i }} }} }}))
      end
      local res = heiko.all(cmds)
      return #res
    end,
    too_many = function()
      local cmds = {{}}
      for i = 1, 70 do
        table.insert(cmds, cmd.time["local"](0))
      end
      return heiko.all(cmds)
    end,
  }},
}})
"#
        );
        block_on_io(async move {
            let files = Files {
                source,
                ..Files::named("fanout")
            };
            let modules = files.modules().unwrap();
            let loaded = load("fanout", files).await.unwrap();
            let kv = Arc::new(Kv::memory(Fuse::never()).await.unwrap());
            // Hold the store session lock across the entire `heiko.all` call:
            // if `Executor` eagerly acquired the store session for `decide`,
            // this would deadlock immediately!
            let _held_store_session = kv.session().await;
            let context = Context {
                store: Some(StoreRef(kv.clone())),
                ..Context::default()
            };
            let decide = Arc::new(Held {
                asked: Notify::new(),
                go: Notify::new(),
                held: Mutex::new(false),
            });
            let executor =
                Executor::new(&loaded, &context, Arc::new(WithDecider(decide)));
            let actor = Actor::new(&modules, "plugin", &json!({})).unwrap();
            let mailbox = Mailbox::new(actor, Arc::new(KeepNothing));
            let ended = tokio::time::timeout(
                Duration::from_secs(3),
                mailbox.call(
                    path(&["actions", "fan"]),
                    json!({}),
                    json!({}),
                    &executor,
                    LIMIT,
                    &CancellationToken::new(),
                    None,
                ),
            )
            .await
            .expect("non-store heiko.all must not deadlock on held store lock");
            assert_eq!(
                ended,
                Ended::Value {
                    value: json!(count)
                }
            );

            // Fan-out above cap must fail cleanly.
            let over = mailbox
                .call(
                    path(&["actions", "too_many"]),
                    json!({}),
                    json!({}),
                    &executor,
                    LIMIT,
                    &CancellationToken::new(),
                    None,
                )
                .await;
            assert!(
                matches!(over, Ended::Error { .. }),
                "fan-out > 64 must fail cleanly: {over:?}"
            );
        });
    }

    /// Pin: when `executor.give()` fails after a step mutates `model`, the
    /// mailbox rolls `actor.model` back to the pre-step value and never
    /// persists the mutated model to `Keep::quiet`.
    #[test]
    fn failed_executor_give_rolls_back_actor_model_and_quiet_checkpoint() {
        use heiko_luau_plugins_host::mailbox::Keep;

        #[derive(Default)]
        struct RecordingKeep {
            quiet_models: std::sync::Mutex<Vec<serde_json::Value>>,
            drawn: std::sync::Mutex<Vec<serde_json::Value>>,
        }

        #[async_trait]
        impl Keep for RecordingKeep {
            async fn stepped(
                &self,
                step: &heiko_luau_plugins_host::actor::Step,
                drawn: Option<Result<serde_json::Value, String>>,
                _place: Option<&str>,
            ) {
                if step.changed
                    && let Some(Ok(view)) = drawn
                {
                    self.drawn.lock().unwrap().push(view);
                }
            }

            async fn quiet(&self, model: &serde_json::Value) {
                self.quiet_models.lock().unwrap().push(model.clone());
            }
        }

        let source = r#"
local heiko = require("heiko")
return heiko.plugin({
  uses = { store = true },
  actions = {
    mutate_and_put = function(_, model)
      model.dirty = true
      heiko.give(heiko.cmd.store.put("k", "v"))
      return "ok"
    end,
    read = function(_, model)
      return model
    end,
  },
})
"#;
        block_on_io(async {
            let files = Files {
                source: source.into(),
                ..Files::named("rollback")
            };
            let modules = files.modules().unwrap();
            let loaded = load("rollback", files).await.unwrap();
            let fuse = Fuse::after(0);
            let kv = Arc::new(Kv::memory(fuse).await.unwrap());
            let context = Context {
                store: Some(StoreRef(kv)),
                ..Context::default()
            };
            let executor = Executor::new(
                &loaded,
                &context,
                Arc::new(heiko_luau_plugins_host::runtime::NoReach),
            );
            let initial = json!({ "clean": 1 });
            let actor = Actor::new(&modules, "plugin", &initial).unwrap();
            let keep = Arc::new(RecordingKeep::default());
            let mailbox = Mailbox::new(actor, keep.clone());

            let ended = mailbox
                .call(
                    path(&["actions", "mutate_and_put"]),
                    json!({}),
                    json!({}),
                    &executor,
                    LIMIT,
                    &CancellationToken::new(),
                    None,
                )
                .await;
            assert!(
                matches!(ended, Ended::Error { .. }),
                "failed give must fail the hook: {ended:?}"
            );
            assert_eq!(
                mailbox.model().await.unwrap(),
                initial,
                "actor.model must roll back when executor.give fails"
            );
            assert_eq!(
                keep.quiet_models.lock().unwrap().as_slice(),
                std::slice::from_ref(&initial),
                "Keep::quiet must only see the rolled-back model"
            );
        });
    }

    /// Pin (ADR 0067): `Mailbox::drawing` invokes its live `env` provider on
    /// every post-step `view()` draw (including after `await` yields), and
    /// cancelling a `CancellationToken` aborts a spinning actor step promptly.
    #[test]
    fn draw_env_updates_between_steps_and_cancel_aborts_spinning_step() {
        use std::sync::atomic::{AtomicU32, Ordering};

        use heiko_luau_plugins_host::mailbox::Keep;

        #[derive(Default)]
        struct Views(std::sync::Mutex<Vec<serde_json::Value>>);

        #[async_trait]
        impl Keep for Views {
            async fn stepped(
                &self,
                _step: &heiko_luau_plugins_host::actor::Step,
                drawn: Option<Result<serde_json::Value, String>>,
                _place: Option<&str>,
            ) {
                if let Some(Ok(view)) = drawn {
                    self.0.lock().unwrap().push(view);
                }
            }
        }

        let source = r#"
local heiko = require("heiko")
return heiko.plugin({
  view = function(model, env)
    return { text = "turn=" .. tostring(env.run.turn) .. " n=" .. tostring(model.n or 0) }
  end,
  actions = {
    bump = function(_, model)
      model.n = (model.n or 0) + 1
    end,
    spin = function()
      while true do end
    end,
  },
})
"#;
        block_on_io(async {
            let files = Files {
                source: source.into(),
                ..Files::named("env-cancel")
            };
            let modules = files.modules().unwrap();
            let loaded = load("env-cancel", files).await.unwrap();
            let executor = Executor::new(
                &loaded,
                &Context::default(),
                Arc::new(heiko_luau_plugins_host::runtime::NoReach),
            );
            let actor = Actor::new(&modules, "plugin", &json!({})).unwrap();
            let views = Arc::new(Views::default());
            let turn = Arc::new(AtomicU32::new(1));
            let turn_for_draw = turn.clone();
            let mailbox = Arc::new(Mailbox::new(actor, views.clone()).drawing(
                path(&["view"]),
                move || {
                    json!({ "run": { "turn": turn_for_draw.load(Ordering::Relaxed) } })
                },
            ));

            turn.store(2, Ordering::Relaxed);
            let ended = mailbox
                .call(
                    path(&["actions", "bump"]),
                    json!({}),
                    json!({}),
                    &executor,
                    LIMIT,
                    &CancellationToken::new(),
                    None,
                )
                .await;
            assert!(matches!(ended, Ended::Value { .. }));
            turn.store(3, Ordering::Relaxed);
            let ended2 = mailbox
                .call(
                    path(&["actions", "bump"]),
                    json!({}),
                    json!({}),
                    &executor,
                    LIMIT,
                    &CancellationToken::new(),
                    None,
                )
                .await;
            assert!(matches!(ended2, Ended::Value { .. }));
            assert_eq!(
                views.0.lock().unwrap().as_slice(),
                &[
                    json!({ "text": "turn=2 n=1" }),
                    json!({ "text": "turn=3 n=2" }),
                ]
            );

            // Cancel a spinning step well before its 5s limit.
            let cancel = CancellationToken::new();
            let trigger = cancel.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(30)).await;
                trigger.cancel();
            });
            let started = std::time::Instant::now();
            let ended = mailbox
                .call(
                    path(&["actions", "spin"]),
                    json!({}),
                    json!({}),
                    &executor,
                    Duration::from_secs(5),
                    &cancel,
                    None,
                )
                .await;
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "cancelled step took {:?}",
                started.elapsed()
            );
            assert!(
                matches!(ended, Ended::Error { ref error } if error.contains("cancelled")),
                "expected cancelled error, got {ended:?}"
            );
        });
    }

    /// Property + pin (ADR 0067): `cmd.tool(name, args)` routes every name —
    /// including built-in host op names like `store_get`, `http`, `infer`, or
    /// `decide` — through the dedicated `tool_call` op so a tool call can
    /// never collide with or invoke internal host commands.
    #[hegel::test(test_cases = 50)]
    fn cmd_tool_namespaces_reserved_op_names_under_tool_call(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;
        use heiko_luau_plugins_host::actor::Message;
        let reserved = [
            "all",
            "decide",
            "http",
            "infer",
            "infer_turn",
            "transcript",
            "measure",
            "hegel",
            "chat_wake",
            "desktop_notice",
            "store_get",
            "store_put",
            "project_store_get",
            "time_local",
            "files_read",
            "blobs_put",
            "secret_has",
            "archive_write",
        ];
        let name = tc.draw(gs::sampled_from(reserved.to_vec()));
        let source = format!(
            r#"
local heiko = require("heiko")
local cmd = heiko.cmd
return heiko.plugin({{
  uses = {{ store = true }},
  actions = {{
    call_it = function()
      return heiko.await(cmd.tool("{name}", {{ key = "secret" }}))
    end,
  }},
}})
"#
        );
        let files = Files {
            source,
            ..Files::named("namespaced")
        };
        let modules = files.modules().unwrap();
        let actor = Actor::new(&modules, "plugin", &json!({})).unwrap();
        let step = actor
            .deliver(
                &Message::Call {
                    id: "m1".into(),
                    path: path(&["actions", "call_it"]),
                    input: json!({}),
                    env: json!({}),
                },
                LIMIT,
            )
            .unwrap();
        let waited =
            step.waits.get("m1").expect("cmd.tool must await a command");
        assert_eq!(waited.op, "tool_call");
        assert_eq!(waited.args["name"], json!(name));
        assert_eq!(waited.args["args"], json!({ "key": "secret" }));

        // Executing against a real host with a populated store must deny
        // the undeclared tool rather than executing `store_get` or any
        // built-in op.
        let loaded = block_on_io(load("namespaced", files)).unwrap();
        let stores = heiko_luau_plugins_host::store::Stores::memory();
        let store = block_on_io(stores.of("namespaced", "r")).unwrap();
        block_on_io(async {
            let mut session = store.session().await;
            session.put("secret", json!("leaked"));
            session.commit().await.unwrap();
        });
        let ctx = Context {
            store: Some(heiko_luau_plugins_host::runtime::StoreRef(store)),
            ..Context::default()
        };
        let out = block_on_io(loaded.call(
            &heiko_luau_plugins_host::runtime::Hook::Action("call_it".into()),
            json!({}),
            &ctx,
            Arc::new(heiko_luau_plugins_host::runtime::NoReach),
            CancellationToken::new(),
        ));
        assert!(
            out.error
                .as_deref()
                .is_some_and(|e| e.contains("uses.tools")),
            "expected uses.tools denial for `{name}`, got {:?}",
            out
        );
        assert_ne!(out.value, json!("leaked"));
    }

    /// Property oracle (ADR 0067): across hook kinds outside a run
    /// (`app_action`, `project_action`, `project_data`, `page`, `job`), capabilities
    /// (`decide`, `store`, `files`) are granted symmetrically and strictly
    /// according to `declaration.uses.*`.
    #[hegel::test(test_cases = 24)]
    fn symmetric_reach_strictly_matches_uses_declaration_model(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;
        use heiko_decide::{
            Answer as DecideAnswer,
            DecideError,
            Decider,
            Request as DecideRequest,
            Response as DecideResponse,
        };
        use heiko_luau_plugins_host::{registry::Registry, runtime::Manifest};

        struct ConstantDecider;
        #[async_trait]
        impl Decider for ConstantDecider {
            async fn ask(
                &self,
                request: &DecideRequest,
            ) -> Result<DecideResponse, DecideError> {
                let answers = request
                    .questions
                    .keys()
                    .map(|id| {
                        (id.clone(), DecideAnswer::Predicate { predicate: 0.9 })
                    })
                    .collect();
                Ok(heiko_decide::fake::response(answers, request))
            }
        }

        let uses_decide: bool = tc.draw(gs::booleans());
        let uses_store: bool = tc.draw(gs::booleans());
        let uses_files: bool = tc.draw(gs::booleans());
        let hook_kind: u8 = tc.draw(gs::integers().min_value(0).max_value(3));

        let files_clause = if uses_files {
            r#"{"repository"}"#
        } else {
            "{}"
        };
        let source = format!(
            r#"
local heiko = require("heiko")
local cmd = heiko.cmd
local function probe()
  local ok_decide = pcall(function()
    return heiko.await(cmd.decide.ask({{
      questions = {{ q = {{ kind = "predicate", question = "ok?" }} }},
    }}))
  end)
  local ok_store = pcall(function()
    heiko.await(cmd.store.put("k", "v"))
    return heiko.await(cmd.store.get("k"))
  end)
  local ok_files = pcall(function()
    return heiko.await(cmd.files.roots())
  end)
  return {{ decide = ok_decide, store = ok_store, files = ok_files }}
end
return heiko.plugin({{
  uses = {{
    decide = {uses_decide},
    store = {uses_store},
    files = {files_clause},
  }},
  actions = {{ check = function() return probe() end }},
  project_data = function() return probe() end,
  jobs = {{
    tick = {{
      every = 60,
      run = function(_, model)
        local r = probe()
        model.decide = r.decide
        model.store = r.store
        model.files = r.files
      end,
    }},
  }},
}})
"#
        );

        let home = tempfile::tempdir().unwrap();
        let files = Files {
            manifest: Manifest::parse(&Manifest::text("probe", "Probe."))
                .unwrap(),
            source,
            ..Files::named("probe")
        };
        let loaded = block_on_io(load("probe", files)).unwrap();
        let repo_dir = home.path().join("repo-data");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let registry = Registry::at(
            home.path().join("plugins"),
            home.path().join("allowed.json"),
            || {},
        )
        .with_built_in(vec![loaded])
        .with_decide(Arc::new(ConstantDecider));
        block_on_io(registry.load_built_in());
        registry.knows_project(&heiko_ui_plugin::ProjectCtx {
            id: "r1".into(),
            name: "r1".into(),
            repos: vec![heiko_ui_plugin::RepoCtx {
                id: heiko_ui_plugin::RepoId("r1".into()),
                project: "r1".into(),
                name: "r1".into(),
                remote: None,
                folder: None,
                dir: repo_dir.clone(),
                checkout: repo_dir.clone(),
                workspaces: repo_dir,
            }],
        });

        let expected = json!({
            "decide": uses_decide,
            "store": uses_store,
            "files": uses_files,
        });
        match hook_kind {
            0 => {
                let out = block_on_io(registry.app_action(
                    "probe",
                    "check",
                    json!({}),
                    None,
                    None,
                ))
                .unwrap();
                assert_eq!(out, expected, "app_action mismatch");
            }
            1 => {
                let out = block_on_io(registry.project_action(
                    "probe",
                    "r1",
                    "check",
                    json!({}),
                    None,
                    None,
                ))
                .unwrap();
                assert_eq!(out, expected, "project_action mismatch");
            }
            2 => {
                let out = block_on_io(registry.project_data("r1"));
                assert_eq!(out.0["probe"], expected, "project_data mismatch");
            }
            _ => {
                let dir = home.path().join("jobs");
                let ticks = heiko_luau_plugins_host::jobs::Ticks::default();
                let job_ref = heiko_luau_plugins_host::runtime::JobRef {
                    stores: registry.stores(),
                    conversations: None,
                };
                block_on_io(heiko_luau_plugins_host::jobs::run(
                    &registry,
                    "probe",
                    "tick",
                    &dir,
                    &ticks,
                    job_ref,
                    CancellationToken::new(),
                ))
                .unwrap();
                let saved: serde_json::Value = serde_json::from_slice(
                    &std::fs::read(dir.join("probe.tick.json")).unwrap(),
                )
                .unwrap();
                assert_eq!(saved["state"], expected, "job mismatch");
            }
        }
    }
}

#[test]
fn step_limit_error_reports_plugin_hook_ops_and_recent_calls() {
    use std::sync::Arc;

    use heiko_luau_plugins_host::{
        runtime::{Context, Files, Hook, NoReach, StoreRef, load},
        store::{Fuse, Kv},
    };
    use serde_json::json;

    let mut files = Files::named("chatty");
    files.source = r#"
local heiko = require("heiko")
return heiko.plugin({
	uses = { store = true },
	jobs = {
		spin = {
			every = 60,
			label = "Spin",
			run = function()
				for i = 1, 300 do
					heiko.await(heiko.cmd.store.get("item-" .. tostring(i)))
				end
			end,
		},
	},
})
"#
    .into();

    let outcome = block_on_io(async {
        let loaded = load("chatty", files).await.unwrap();
        let kv = Arc::new(Kv::memory(Fuse::never()).await.unwrap());
        let cx = Context {
            store: Some(StoreRef(kv)),
            ..Context::default()
        };
        loaded
            .call(
                &Hook::Job("spin".into()),
                json!(null),
                &cx,
                Arc::new(NoReach),
                CancellationToken::new(),
            )
            .await
    });
    let error = outcome.error.expect("expected step-limit error");
    assert!(
        error.contains("the hook exceeded the 256-step limit"),
        "missing base step-limit message: {error}"
    );
    assert!(
        error.contains("plugin: chatty"),
        "missing plugin name in diagnostic: {error}"
    );
    assert!(
        error.contains("hook: jobs.spin.run"),
        "missing hook path in diagnostic: {error}"
    );
    assert!(
        error.contains("store_get=256"),
        "missing op count in diagnostic: {error}"
    );
    assert!(
        error.contains("store_get(item-256)"),
        "missing recent call target in diagnostic: {error}"
    );
}
