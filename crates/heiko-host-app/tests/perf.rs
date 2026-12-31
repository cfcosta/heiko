//! A measurement, not a check: what a run costs the host when the model
//! answers at once, with every built-in plugin on. `scripts/perf.sh`
//! runs it and prints what `heiko-perf` kept.
//!
//! | Property | Kind |
//! |---|---|
//! | a scripted run of many turns ends, and its hooks were measured | example, ignored |

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::time::{Duration, Instant};

use heiko_agent::event::RunEvent;
use heiko_testing::scripted::ScriptedModel;
use heiko_ui_state::models::ModelChoice;
use serde_json::json;

use crate::common::host::{
    REPO,
    StartWork as _,
    fresh_checkout,
    host_in_dir,
    own_dir,
};

const WAIT: Duration = Duration::from_secs(300);

/// How many turns the run takes, each with three tool calls.
const TURNS: usize = 60;

#[test]
#[ignore = "a measurement: scripts/perf.sh runs it"]
fn a_scripted_run_of_many_turns_is_measured() {
    let mut llm = ScriptedModel::new();
    for turn in 0..TURNS {
        let path = format!("notes/{turn}.md");
        let ls = crate::common::script_call("ls", &json!({ "path": "." }));
        let read = crate::common::script_call("read", &json!({ "path": path }));
        llm = llm.turn(|t| {
            t.text("Next file.")
                .tool_call("codemode", ls)
                .tool_call(
                    "write",
                    json!({ "path": path, "content": "one\ntwo\n".repeat(40) }),
                )
                .tool_call("codemode", read)
                .usage(20_000 + 500 * turn as u64, 300)
        });
    }
    let llm = llm.turn(|t| t.text("All done."));

    let dir = own_dir();
    let (host, mut events) = host_in_dir(&dir, llm, fresh_checkout());
    host.measure_lag();

    let started = Instant::now();
    let view = host
        .block_on(host.start("tidy the notes", &ModelChoice::default(), REPO))
        .unwrap();
    let mut turns = 0;
    loop {
        assert!(started.elapsed() < WAIT, "no RunEnd within {WAIT:?}");
        match crate::common::host::try_run_event(&mut events) {
            Ok(RunEvent::RunEnd { run, .. }) if run == view.id => break,
            Ok(RunEvent::TurnEnd { run, .. }) if run == view.id => turns += 1,
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(1)),
        }
    }
    let whole = started.elapsed();
    heiko_perf::record("run", "whole", whole);
    assert!(turns > TURNS, "{turns} turns");

    let report = heiko_perf::report();
    assert!(report.groups.contains_key("hook"), "{report:?}");
    println!(
        "{TURNS} turns of three tool calls, the model answering at once: \
         {:.0} ms a turn\n",
        whole.as_secs_f64() * 1000. / turns as f64
    );
    println!("{}", report.table());
}
