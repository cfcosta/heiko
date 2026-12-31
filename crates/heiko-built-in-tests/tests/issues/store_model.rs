//! The store (ADR 0048, "2. The store"): the plugin's tools on the real
//! SQLite store, one to three at once, with a clock moved forward and
//! back, and after every step the store reads back exactly what the
//! reference model, which makes each change the slow, plain way, says.
//! Calls at once are each one step, in some order: one of the orders
//! explains every answer and what the store keeps.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::sync::Arc;

use hegel::{TestCase, generators as gs};
use heiko_luau_plugins::store::{Fuse, Kv};
use heiko_testing::block_on_io;
use serde_json::Value;
use support::{
    Plugin,
    kept,
    store::{Op, Step, Store, draw_step, explain},
};

use super::support;

/// Makes `batch`'s calls at once, and answers the model after them:
/// some order of them explains every answer and what the store keeps.
fn at_once(
    plugin: &Plugin,
    store: &Arc<Kv>,
    model: &Store,
    batch: &[Step],
) -> (Store, Vec<Result<Value, String>>) {
    let answers: Vec<Result<Value, String>> = block_on_io(futures_join(
        batch
            .iter()
            .map(|step| {
                let (hook, input) = step.call();
                async move {
                    plugin.call(store, &step.run, step.now, hook, input).await
                }
            })
            .collect(),
    ));
    let kept_now = block_on_io(kept(store));
    (explain(model, batch, &answers, &kept_now), answers)
}

fn run_model(tc: TestCase, steps: usize) {
    let plugin = Plugin::new();
    let store = Arc::new(block_on_io(Kv::memory(Fuse::never())).unwrap());
    let mut model = Store::default();
    let mut now: i64 = 1_793_700_000;
    for _ in 0..steps {
        let writers: usize = tc.draw(gs::integers().min_value(1).max_value(3));
        let batch: Vec<Step> = (0..writers)
            .map(|_| draw_step(&tc, &model, &mut now))
            .collect();
        model = at_once(&plugin, &store, &model, &batch).0;
    }
}

/// Runs `futures` at once, answering in their order.
async fn futures_join<F: std::future::Future>(
    futures: Vec<F>,
) -> Vec<F::Output> {
    futures_util::future::join_all(futures).await
}

#[hegel::test(test_cases = 60)]
fn the_store_keeps_what_the_model_says(tc: TestCase) {
    run_model(tc, 20);
}

#[hegel::test(test_cases = 1000)]
#[ignore = "nightly"]
fn the_store_keeps_what_the_model_says_nightly(tc: TestCase) {
    run_model(tc, 60);
}

/// Found by the model, when a run held an issue by a claim: a run
/// filed an issue while another deleted the one it held, and the call
/// answered "there is no issue" of one it never named. An issue a run
/// works on is no longer deleted, so the filing finds it whatever the
/// order: the delete is refused, and the new issue is found while it.
#[test]
fn an_issue_is_filed_as_the_one_its_run_works_on_is_deleted() {
    let plugin = Plugin::new();
    let store = Arc::new(block_on_io(Kv::memory(Fuse::never())).unwrap());
    let now: i64 = 1_793_700_000;
    let at = |run: &str, op: Op| Step {
        run: run.into(),
        now,
        op,
    };
    let create = |kind: &str, parent: Option<String>| Op::Create {
        title: "issue 0".into(),
        kind: kind.into(),
        priority: 0,
        criteria: 0,
        parent,
        blocked_by: Vec::new(),
    };
    let mut model = Store::default();
    let mut filed = Vec::new();
    for kind in ["epic", "task"] {
        let (next, answers) =
            at_once(&plugin, &store, &model, &[at("r1", create(kind, None))]);
        model = next;
        let id = answers[0].as_ref().unwrap()["issue"]["id"]
            .as_str()
            .unwrap();
        filed.push(id.to_owned());
    }
    let (epic, own) = (filed[0].clone(), filed[1].clone());
    let started = at(
        "r1",
        Op::Started {
            run: "r2".into(),
            issue: Some(own.clone()),
        },
    );
    model = at_once(&plugin, &store, &model, &[started]).0;
    assert_eq!(model.of_run("r2"), Some(own.clone()));
    assert_eq!(model.shown(&own), "in_progress");

    let batch = [
        at("r1", Op::Delete { id: own.clone() }),
        at("r1", Op::RunEnd),
        at("r2", create("task", Some(epic.clone()))),
    ];
    let (model, answers) = at_once(&plugin, &store, &model, &batch);
    assert!(answers[0].is_err(), "{answers:#?}");
    assert!(answers[1..].iter().all(Result::is_ok), "{answers:#?}");
    assert!(model.issues.contains_key(&own));
    assert_eq!(
        model.issues[&format!("{epic}.1")]["links"],
        serde_json::json!([
            { "id": epic, "kind": "parent" },
            { "id": own, "kind": "found_while" },
        ])
    );
}

/// Found by the model: a run ends, which asks for a move, as its agent
/// closes the issue. Either order leaves the same issue, but asks for one
/// move or two, so the next move's number says which it was. (The model
/// took the first order that left the same issues.)
#[test]
fn a_run_ends_as_its_agent_closes_its_issue() {
    let plugin = Plugin::new();
    let store = Arc::new(block_on_io(Kv::memory(Fuse::never())).unwrap());
    let mut model = Store::default();
    let at = |run: &str, op: Op| Step {
        run: run.into(),
        now: 1_793_700_000,
        op,
    };
    let open = || Op::Open {
        id: None,
        title: "opened".into(),
    };
    let propose = |to: &str| Op::Propose {
        id: None,
        to: to.into(),
        reason: "the reason".into(),
    };
    for n in 0..20 {
        let (ends, waits) = (format!("ends{n}"), format!("waits{n}"));
        for batch in [
            vec![at(&ends, open()), at(&waits, open())],
            vec![at(&ends, Op::RunEnd), at(&ends, propose("done"))],
            vec![at(&waits, propose("blocked"))],
        ] {
            let (next, answers) = at_once(&plugin, &store, &model, &batch);
            assert!(answers.iter().all(Result::is_ok), "{answers:#?}");
            model = next;
        }
        let closed = model.of_run(&ends).unwrap();
        assert_eq!(model.shown(&closed), "done");
        assert!(!model.moves.contains_key(&closed));
    }
}

/// A run moves no issue: its end proposes, the person confirms, and a
/// bookmark asks again where the person refused. Each call one step on
/// the real store, held to the model.
#[test]
fn a_run_proposes_and_the_person_confirms() {
    let plugin = Plugin::new();
    let store = Arc::new(block_on_io(Kv::memory(Fuse::never())).unwrap());
    let mut now: i64 = 1_793_700_000;
    let mut model = Store::default();
    let mut step = |model: &mut Store, run: &str, op: Op| {
        now += 10;
        let step = Step {
            run: run.into(),
            now,
            op,
        };
        let (next, answers) = at_once(&plugin, &store, model, &[step]);
        *model = next;
        answers.into_iter().next().unwrap()
    };
    // It starts on no issue, and opens its own as it turns to code.
    let started = step(
        &mut model,
        "r1",
        Op::Started {
            run: "r1".into(),
            issue: None,
        },
    );
    assert_eq!(started, Ok(serde_json::Value::Null), "it has no issue");
    assert!(model.issues.is_empty(), "none is made");
    step(&mut model, "r1", Op::RunEnd).unwrap();
    assert!(
        model.moves.is_empty(),
        "a run with no issue proposes nothing"
    );
    let opened = step(
        &mut model,
        "r1",
        Op::Open {
            id: None,
            title: "Honor the header".into(),
        },
    );
    let id = opened.unwrap()["issue"]["id"].as_str().unwrap().to_owned();
    assert_eq!(model.shown(&id), "in_progress");
    assert_eq!(model.issues[&id]["maker"], "agent");
    assert_eq!(model.of_run("r1"), Some(id.clone()));
    step(&mut model, "r1", Op::RunEnd).unwrap();
    assert_eq!(model.shown(&id), "in_progress", "its end moves nothing");
    assert_eq!(model.moves[&id]["to"], "in_review");
    step(&mut model, "r1", Op::Refuse { mv: "mv-1".into() }).unwrap();
    step(&mut model, "r1", Op::RunEnd).unwrap();
    assert!(model.moves.is_empty(), "refused, it is not asked again");
    step(
        &mut model,
        "r1",
        Op::Bookmarked {
            run: "r1".into(),
            repo: "a".into(),
        },
    )
    .unwrap();
    assert_eq!(model.moves[&id]["title"], "Bookmark saved in a");
    step(&mut model, "r1", Op::Confirm { mv: "mv-2".into() }).unwrap();
    assert_eq!(model.shown(&id), "done");
    assert_eq!(model.issues[&id]["close_reason"], "Bookmark saved in a");
    assert!(model.moves.is_empty());
}

/// Found by the model: heiko tells of one run twice at once, once with
/// no issue and once on an issue there is, as a retry, while
/// its agent opens its issue. Whichever the store takes first decides
/// the run's issue: the run is one issue's, and no second issue is
/// made for it. (The model took the first answer for a new issue's id
/// in every order, and so called an id taken that was the run's own.)
#[test]
fn a_run_told_of_twice_at_once_is_one_issues() {
    let plugin = Plugin::new();
    let store = Arc::new(block_on_io(Kv::memory(Fuse::never())).unwrap());
    let now: i64 = 1_793_700_000;
    let at = |run: &str, op: Op| Step {
        run: run.into(),
        now,
        op,
    };
    let create = at(
        "r1",
        Op::Create {
            title: "issue 0".into(),
            kind: "task".into(),
            priority: 2,
            criteria: 0,
            parent: None,
            blocked_by: Vec::new(),
        },
    );
    let (mut model, answers) =
        at_once(&plugin, &store, &Store::default(), &[create]);
    let there = answers[0].as_ref().unwrap()["issue"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for _ in 0..20 {
        let run = format!("f{}", model.issues.len());
        let batch = [
            at(
                "r2",
                Op::Started {
                    run: run.clone(),
                    issue: None,
                },
            ),
            at(
                "r1",
                Op::Started {
                    run: run.clone(),
                    issue: Some(there.clone()),
                },
            ),
        ];
        let opens = at(
            &run,
            Op::Open {
                id: None,
                title: "opened".into(),
            },
        );
        let batch = [batch[0].clone(), batch[1].clone(), opens];
        let (next, answers) = at_once(&plugin, &store, &model, &batch);
        let said: Vec<&serde_json::Value> = answers[..2]
            .iter()
            .filter_map(|answer| answer.as_ref().ok())
            .filter(|said| !said.is_null())
            .collect();
        assert!(
            said.windows(2).all(|two| two[0] == two[1]),
            "one run, one issue"
        );
        let holders = next
            .issues
            .values()
            .filter(|issue| {
                issue["runs"]
                    .as_array()
                    .is_some_and(|runs| runs.contains(&serde_json::json!(run)))
            })
            .count();
        assert_eq!(holders, 1, "{run} is one issue's");
        model = next;
    }
}
