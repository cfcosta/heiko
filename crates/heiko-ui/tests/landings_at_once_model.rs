//! Landing calls at once, against what a landing may leave (ADR 0076,
//! 0077): a top-level run that committed a file and a fork of it that
//! committed another, then any mix of previews, landing targets,
//! forecasts, landings and drops on either, all at once on the host's
//! runtime.
//!
//! Whatever the interleaving, heiko makes no run of its own (a landing
//! check once made a repository's "main" run on first use, and a race
//! made nine), the top-level run never lands, the fork ends at most once
//! and as what succeeded said, and a fork that landed on a parent still
//! there is at the parent's head.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{future::Future, pin::Pin};

use hegel::{TestCase, generators as gs};
use heiko_agent::tool::RunId;
use heiko_testing::scripted::ScriptedModel;
use heiko_ui::host::Host;
use heiko_ui_remote::{models::ModelChoice, view::Ending};

use crate::host::{host, top_level, until_end, wait_until_done};

/// Which of the two runs a call is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, hegel::PrettyPrintable)]
enum Target {
    /// The top-level run.
    Top,
    /// Its fork.
    Fork,
}

/// One call the interfaces may make while others are going.
#[derive(Debug, Clone, Copy, PartialEq, Eq, hegel::PrettyPrintable)]
enum Call {
    Preview(Target),
    Targets(Target),
    Forecast(Target),
    Forecasts(Target),
    Untouched(Target),
    Land(Target),
    Drop(Target),
}

#[hegel::composite]
fn call(tc: &TestCase) -> Call {
    let target = if tc.draw(gs::booleans()) {
        Target::Top
    } else {
        Target::Fork
    };
    match tc.draw(gs::integers::<u8>().max_value(6)) {
        0 => Call::Preview(target),
        1 => Call::Targets(target),
        2 => Call::Forecast(target),
        3 => Call::Forecasts(target),
        4 => Call::Untouched(target),
        5 => Call::Land(target),
        _ => Call::Drop(target),
    }
}

/// What a call came to: whether it went through.
type Done = (Call, bool);

/// `call` on `run`, as a future that says whether it went through.
fn run_call<'a>(
    host: &'a Host,
    call: Call,
    run: &'a RunId,
) -> Pin<Box<dyn Future<Output = Done> + 'a>> {
    Box::pin(async move {
        let went = match call {
            Call::Preview(_) => host.preview_landing(run).await.is_ok(),
            Call::Targets(_) => host.landing_targets(run).await.is_ok(),
            Call::Forecast(_) => host.forecast_landing(run).await.is_ok(),
            Call::Forecasts(_) => host.forecast_landings(run).await.is_ok(),
            Call::Untouched(_) => host.untouched_of(run).await.is_ok(),
            Call::Land(_) => host.land(run).await.is_ok(),
            Call::Drop(_) => host.drop_child(run).await.is_ok(),
        };
        (call, went)
    })
}

#[hegel::test(
    test_cases = 15,
    suppress_health_check = [hegel::HealthCheck::TooSlow]
)]
fn landing_calls_at_once_leave_what_a_landing_may(tc: TestCase) {
    let calls: Vec<Call> = tc.draw(gs::vecs(call()).min_size(1).max_size(8));
    let write = |path: &str| serde_json::json!({ "path": format!("repo/{path}"), "content": "x\n" });
    let commit = |message: &str| {
        crate::common::script_call(
            "vcs_commit",
            &serde_json::json!({ "message": message }),
        )
    };
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("write", write("m.txt")))
        .turn(|t| t.tool_call("codemode", commit("feat: m")))
        .turn(|t| t.text("done"))
        .turn(|t| t.tool_call("write", write("c.txt")))
        .turn(|t| t.tool_call("codemode", commit("feat: c")))
        .turn(|t| t.text("done too"));
    let (host, mut events) = host(llm);
    let top = top_level(&host, "write m");
    until_end(&mut events);
    wait_until_done(&host, &top);
    let fork = host
        .block_on(host.fork(&top, None, "write c", &ModelChoice::default()))
        .unwrap()
        .id;
    until_end(&mut events);
    wait_until_done(&host, &fork);

    let futures = calls.iter().map(|&call| {
        let run = match call {
            Call::Preview(target)
            | Call::Targets(target)
            | Call::Forecast(target)
            | Call::Forecasts(target)
            | Call::Untouched(target)
            | Call::Land(target)
            | Call::Drop(target) => match target {
                Target::Top => &top,
                Target::Fork => &fork,
            },
        };
        run_call(&host, call, run)
    });
    let done: Vec<Done> =
        host.block_on(futures_util::future::join_all(futures));
    let went =
        |wanted: Call| done.iter().any(|&(call, ok)| call == wanted && ok);

    // heiko made no run: the two there were, and only they.
    let mut runs: Vec<RunId> = host
        .block_on(host.history())
        .unwrap()
        .into_iter()
        .flat_map(|view| {
            let children: Vec<RunId> =
                view.children.iter().map(|child| child.id.clone()).collect();
            std::iter::once(view.id).chain(children)
        })
        .collect();
    runs.sort_by(|a, b| a.0.cmp(&b.0));
    runs.dedup();
    let mut expected = vec![top.clone(), fork.clone()];
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(runs, expected, "a run nobody started");

    // The top-level run lands nowhere.
    assert!(!went(Call::Land(Target::Top)), "a top-level run landed");
    let top_ending = host.block_on(host.ending_of(&top)).unwrap();
    assert!(
        matches!(top_ending, None | Some(Ending::Dropped)),
        "{top_ending:?}"
    );
    if went(Call::Drop(Target::Top)) {
        assert_eq!(top_ending, Some(Ending::Dropped));
    }

    // The fork ends at most once, as what went through says.
    let landed = went(Call::Land(Target::Fork));
    let dropped = went(Call::Drop(Target::Fork));
    assert!(!(landed && dropped), "the fork landed and was dropped");
    let fork_ending = host.block_on(host.ending_of(&fork)).unwrap();
    match (landed, dropped) {
        (true, _) => assert!(
            matches!(fork_ending, Some(Ending::Landed { .. })),
            "{fork_ending:?}"
        ),
        (_, true) => assert_eq!(fork_ending, Some(Ending::Dropped)),
        (false, false) => assert_eq!(fork_ending, None),
    }

    // A fork that landed on a parent still there is at its head.
    if landed && top_ending.is_none() {
        let checkout = crate::common::checkout(&host, "repo");
        let checkout = checkout.blocking();
        let head = checkout
            .head(&heiko_vcs_host::Head::Run(top.clone()))
            .unwrap()
            .expect("the parent's head");
        assert!(checkout.file_at(&head, "c.txt").unwrap().is_some());
    }
}

/// Pinned from `landing_calls_at_once_leave_what_a_landing_may`: racing
/// `drop_child` and `land` on the same fork must serialize so at most one
/// succeeds and the stored ending matches the winner.
#[test]
fn concurrent_land_and_drop_on_the_same_fork_never_both_succeed() {
    let write = |path: &str| {
        serde_json::json!({ "path": format!("repo/{path}"), "content": "x\n" })
    };
    let commit = |message: &str| {
        crate::common::script_call(
            "vcs_commit",
            &serde_json::json!({ "message": message }),
        )
    };
    for round in 0..8 {
        let llm = ScriptedModel::new()
            .turn(|t| t.tool_call("write", write("m.txt")))
            .turn(|t| t.tool_call("codemode", commit("feat: m")))
            .turn(|t| t.text("done"))
            .turn(|t| t.tool_call("write", write("c.txt")))
            .turn(|t| t.tool_call("codemode", commit("feat: c")))
            .turn(|t| t.text("done too"));
        let (host, mut events) = host(llm);
        let top = top_level(&host, "write m");
        until_end(&mut events);
        wait_until_done(&host, &top);
        let fork = host
            .block_on(host.fork(
                &top,
                None,
                "write c",
                &ModelChoice::default(),
            ))
            .unwrap()
            .id;
        until_end(&mut events);
        wait_until_done(&host, &fork);

        let calls = if round % 2 == 0 {
            vec![
                Call::Forecasts(Target::Top),
                Call::Land(Target::Top),
                Call::Drop(Target::Fork),
                Call::Land(Target::Fork),
            ]
        } else {
            vec![Call::Land(Target::Fork), Call::Drop(Target::Fork)]
        };
        let futures = calls.iter().map(|&call| {
            let run = match call {
                Call::Preview(t)
                | Call::Targets(t)
                | Call::Forecast(t)
                | Call::Forecasts(t)
                | Call::Untouched(t)
                | Call::Land(t)
                | Call::Drop(t) => match t {
                    Target::Top => &top,
                    Target::Fork => &fork,
                },
            };
            run_call(&host, call, run)
        });
        let done: Vec<Done> =
            host.block_on(futures_util::future::join_all(futures));
        let went =
            |wanted: Call| done.iter().any(|&(call, ok)| call == wanted && ok);
        let landed = went(Call::Land(Target::Fork));
        let dropped = went(Call::Drop(Target::Fork));
        assert!(
            !(landed && dropped),
            "round {round}: the fork landed and was dropped"
        );
        assert!(
            landed || dropped,
            "round {round}: one of land or drop must succeed"
        );
        let fork_ending = host.block_on(host.ending_of(&fork)).unwrap();
        if landed {
            assert!(matches!(fork_ending, Some(Ending::Landed { .. })));
        } else {
            assert_eq!(fork_ending, Some(Ending::Dropped));
        }
    }
}
