//! heiko-reasoning in a host: Luau now (ADR 0050), run by heiko-luau-plugins,
//! so these tests install the app's plugins, the Luau half among them.
//! On auto, the decider's pick is the effort the model is asked at and the
//! plan's; an effort someone chose is not scored; the Models screen's
//! settings reach it; and each message is scored again, its notes after
//! the message they were for.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::sync::{Arc, Mutex};

use heiko_agent::event::{RunEvent, StopReason};
use heiko_ai::responses::request::ReasoningEffort;
use heiko_testing::scripted::ScriptedModel;
use heiko_ui::host::Host;
use heiko_ui_state::{
    models::{Effort, ModelChoice},
    view::{Item, RunView},
};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::common::host::{
    REPO,
    fresh_checkout,
    host_in_dir,
    own_dir,
    until_end,
    wait_until_done,
};

/// A host on `llm` with one repository, its decider `decide`.
fn host_on(
    llm: &ScriptedModel,
    decide: heiko_decide::fake::FakeDecider,
) -> (Host, UnboundedReceiver<RunEvent>) {
    let dir = own_dir();
    crate::common::enable_all_luau_plugins(&dir);
    let (host, events) = host_in_dir(&dir, llm.clone(), fresh_checkout());
    (
        host.with_service(heiko_decide::Upstream(Arc::new(decide))),
        events,
    )
}

/// heiko-reasoning's state in `view`, as heiko-luau-plugins' fold keeps it.
fn reasoning_of(view: &RunView) -> Value {
    view.plugin_states
        .get(heiko_luau_plugins::NAME)
        .map(|state| {
            state.json()["plugins"][heiko_luau_plugins::names::REASONING]["state"]
                .clone()
        })
        .unwrap_or_default()
}

/// The key a note of heiko-reasoning's is anchored at, if `key` is one.
fn note_key(key: &str) -> Option<&str> {
    key.strip_prefix(&format!("note-{}-", heiko_luau_plugins::names::REASONING))
}

/// A decider that scores each request with `probabilities`, one per level,
/// at `confidence`, and leases `lease` when asked.
fn scoring(
    probabilities: Vec<f64>,
    confidence: f64,
    lease: &'static str,
) -> heiko_decide::fake::FakeDecider {
    heiko_decide::fake::FakeDecider::new(move |request| {
        let answers = request
            .questions
            .keys()
            .map(|id| {
                let answer = if id == "lease" {
                    heiko_decide::Answer::Choice {
                        choice: lease.into(),
                        probabilities: [(lease.to_owned(), 0.9)].into(),
                        confidence: 0.9,
                    }
                } else {
                    heiko_decide::Answer::Score {
                        score: 3.0,
                        probabilities: probabilities
                            .iter()
                            .enumerate()
                            .map(|(n, p)| (n.to_string(), *p))
                            .collect(),
                        confidence,
                    }
                };
                (id.clone(), answer)
            })
            .collect();
        Ok(heiko_decide::fake::response(answers, request))
    })
}

/// The Plugins screen lists heiko-reasoning among heiko's Luau plugins.
#[test]
fn it_is_listed_among_the_luau_plugins() {
    let llm = ScriptedModel::new();
    let (host, _events) = host_on(&llm, scoring(vec![1.0], 0.9, "one_call"));
    let catalog = host.block_on(host.catalog());
    let luau = catalog
        .plugins
        .iter()
        .find(|plugin| plugin.name == heiko_luau_plugins::NAME)
        .expect("heiko-luau-plugins is listed");
    let entry = luau
        .entries
        .iter()
        .find(|entry| entry.name == heiko_luau_plugins::names::REASONING)
        .unwrap_or_else(|| panic!("heiko-reasoning is a row: {luau:?}"));
    assert_eq!(entry.note, None, "it loads and passes its tests");
}

#[test]
fn auto_reasoning_takes_the_effort_decide_picks() {
    let llm = ScriptedModel::new().turn(|t| t.text("done"));
    // The decider is sure the task wants high.
    let decide = scoring(vec![0.01, 0.02, 0.09, 0.84, 0.04], 0.84, "one_call");
    let (host, mut events) = host_on(&llm, decide);
    let auto = ModelChoice::new("gpt-5.5", Effort::Auto);
    let mut view = host
        .block_on(host.start("track down the race", &auto, REPO))
        .unwrap();
    for event in until_end(&mut events) {
        view.apply(&event);
    }
    wait_until_done(&host, &view.id);
    assert_eq!(
        llm.requests()[0].settings.reasoning,
        Some(ReasoningEffort::High)
    );
    // The plan's reasoning, as heiko-reasoning's state says it.
    let chosen = |view: &RunView| reasoning_of(view)["plan"] == "high";
    assert!(chosen(&view), "{:?}", view.plugin_states);
    assert!(view.items.iter().any(|item| matches!(item,
        Item::Anchor { key, .. } if note_key(key).is_some())));
    // History shows it again, from the plugin's record.
    assert!(chosen(&host.block_on(host.history()).unwrap()[0]));

    // An effort someone chose is not scored: the decider is never asked, and
    // the run asks the model at that effort and ends as it should.
    let llm = ScriptedModel::new().turn(|t| t.text("ok"));
    let decide = heiko_decide::fake::FakeDecider::predicates(|_| 0.5);
    let (host, mut events) = host_on(&llm, decide.clone());
    let low = ModelChoice::new("gpt-5.5", Effort::Low);
    let run = host
        .block_on(host.start("rename a variable", &low, REPO))
        .unwrap();
    let stops: Vec<StopReason> = until_end(&mut events)
        .into_iter()
        .filter_map(|event| match event {
            RunEvent::RunEnd { stop, .. } => Some(stop),
            _ => None,
        })
        .collect();
    wait_until_done(&host, &run.id);
    assert_eq!(stops, [StopReason::Stop]);
    assert!(decide.requests().is_empty(), "{:?}", decide.requests());
    assert_eq!(
        llm.requests()[0].settings.reasoning,
        Some(ReasoningEffort::Low)
    );
}

/// The settings the person gives heiko-reasoning, as heiko-luau-plugins
/// keeps them, reach it: asked to decide again between steps, it asks
/// The decider how long the effort holds; asked for more confidence than the decider
/// has, it keeps the default.
#[test]
fn reasoning_settings_reach_the_plugin() {
    let llm = ScriptedModel::new().turn(|t| t.text("done"));
    // 0.84 sure of high, and sure the effort holds for one call.
    let decide = scoring(vec![0.01, 0.02, 0.09, 0.84, 0.04], 0.84, "one_call");
    let (host, mut events) = host_on(&llm, decide.clone());
    let mut settings = heiko_ui_state::models::ModelSettings::default();
    settings.plugins.insert(
        heiko_luau_plugins::NAME.into(),
        json!({ "plugins": {
            heiko_luau_plugins::names::REASONING: { "redecide": true, "threshold": 0.9 },
        } }),
    );
    host.block_on(host.save_settings(settings)).unwrap();
    let auto = ModelChoice::new("gpt-5.5", Effort::Auto);
    let view = host
        .block_on(host.start("track down the race", &auto, REPO))
        .unwrap();
    until_end(&mut events);
    wait_until_done(&host, &view.id);
    let asked = decide.requests();
    assert!(
        asked[0].questions.contains_key("lease"),
        "deciding again asks how long the effort holds"
    );
    assert_eq!(
        llm.requests()[0].settings.reasoning,
        None,
        "0.84 is short of 0.9: the model's default"
    );
}

/// Each message of a chat on auto is scored on its own: an effort
/// heiko-reasoning picked does not carry over. History shows each choice
/// after the message it was for.
#[test]
fn each_message_is_scored_again() {
    let llm = ScriptedModel::new()
        .turn(|t| t.text("fine, thanks"))
        .turn(|t| t.text("a long answer"));
    // gpt-5.5's levels: none, low, medium, high, xhigh. The first
    // message wants none, the second xhigh.
    let wants = Arc::new(Mutex::new(vec![4, 0]));
    let decide = heiko_decide::fake::FakeDecider::new(move |request| {
        let level = wants.lock().unwrap().pop().unwrap();
        let answers = request
            .questions
            .keys()
            .map(|id| {
                let probabilities = (0..5)
                    .map(|n| {
                        (n.to_string(), if n == level { 0.96 } else { 0.01 })
                    })
                    .collect();
                (
                    id.clone(),
                    heiko_decide::Answer::Score {
                        score: level as f64,
                        probabilities,
                        confidence: 0.96,
                    },
                )
            })
            .collect();
        Ok(heiko_decide::fake::response(answers, request))
    });
    let (host, mut events) = host_on(&llm, decide);
    let auto = ModelChoice::new("gpt-5.5", Effort::Auto);
    let mut view = host
        .block_on(host.start("how are you?", &auto, REPO))
        .unwrap();
    for event in until_end(&mut events) {
        view.apply(&event);
    }
    wait_until_done(&host, &view.id);
    // What the composer sends next: auto again, not the picked none.
    let effort = view
        .plan
        .iter()
        .find(|f| f.name == "Effort")
        .and_then(|f| Effort::parse(&f.value))
        .unwrap_or(Effort::Auto);
    let next = ModelChoice::new(view.model.clone(), effort);
    assert_eq!(next, auto);
    host.block_on(host.resume(&view.id, "prove the Riemann hypothesis", &next))
        .unwrap();
    until_end(&mut events);
    wait_until_done(&host, &view.id);
    let asked: Vec<_> = llm
        .requests()
        .iter()
        .map(|request| request.settings.reasoning)
        .collect();
    assert_eq!(
        asked,
        [Some(ReasoningEffort::None), Some(ReasoningEffort::Xhigh)]
    );

    // History: each choice right after its message.
    let history = host.block_on(host.history()).unwrap();
    let state = reasoning_of(&history[0]);
    let order: Vec<String> = history[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Item::User(text) => Some(format!("user: {text}")),
            Item::Anchor { key, .. } => {
                let note = &state["notes"][note_key(key)?];
                note["text"]
                    .as_str()
                    .or(note["message"].as_str())
                    .map(str::to_owned)
            }
            Item::Text(text) => Some(format!("reply: {text}")),
            _ => None,
        })
        .collect();
    assert_eq!(
        order,
        [
            "user: how are you?",
            "picked **none** reasoning for this message",
            "reply: fine, thanks",
            "user: prove the Riemann hypothesis",
            "reasoning **none** → **xhigh**",
            "reply: a long answer",
        ]
    );
}
