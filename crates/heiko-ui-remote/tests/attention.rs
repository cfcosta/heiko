//! What a chat's row says about whether it needs the person
//! (`heiko_ui_remote::attention`): one state from any facts about a run,
//! the same as a small reference that lists every state the facts allow
//! and takes the most pressing.

use hegel::{
    TestCase,
    generators::{self as gs, Generator as _},
};
use heiko_agent::tool::RunId;
use heiko_ui_remote::{
    attention::{Attention, Facts, Forecast, Queued, Status},
    view::Ending,
};

#[hegel::composite]
fn facts(tc: &TestCase) -> Facts {
    let status = tc.draw(
        gs::sampled_from(vec![
            Status::Live,
            Status::Stopped,
            Status::Failed,
            Status::Interrupted,
        ])
        .print_as_debug(),
    );
    let forecast = tc.draw(gs::booleans()).then(|| {
        let files = tc.draw(gs::integers::<usize>().max_value(3));
        Forecast {
            changes: tc.draw(gs::integers::<usize>().max_value(4)),
            conflicts: (0..files).map(|n| format!("src/{n}.rs")).collect(),
        }
    });
    Facts {
        status,
        turn: tc.draw(gs::integers::<u32>().max_value(40)),
        asks: tc
            .draw(gs::booleans())
            .then(|| tc.draw(gs::from_regex(r"[A-Z][a-z ]{0,20}\?"))),
        forecast,
        ending: tc.draw(
            gs::sampled_from(vec![
                None,
                Some(Ending::Landed {
                    on: RunId("main".into()),
                    changes: 2,
                }),
                Some(Ending::Dropped),
            ])
            .print_as_debug(),
        ),
        queued: tc.draw(gs::booleans()).then(|| Queued {
            position: tc
                .draw(gs::integers::<usize>().min_value(1).max_value(4)),
            needs_confirmation: tc.draw(gs::booleans()),
        }),
        main_conflicts: tc.draw(gs::booleans()).then(|| {
            let files =
                tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
            (0..files).map(|n| format!("lib/{n}.rs")).collect()
        }),
    }
}

/// Every state `facts` allow, each with how pressing it is (lower wins).
fn allowed(facts: &Facts) -> Vec<(u8, Attention)> {
    let live = facts.status == Status::Live;
    let stopped = facts.status == Status::Stopped;
    let conflicts = facts
        .forecast
        .as_ref()
        .map(|forecast| forecast.conflicts.clone())
        .unwrap_or_default();
    let changes = facts.forecast.as_ref().map_or(0, |f| f.changes);
    let mut allowed = vec![(9, Attention::Idle)];
    match facts.ending {
        Some(Ending::Landed { .. } | Ending::Merged { .. }) => {
            allowed.push((0, Attention::Landed));
        }
        Some(Ending::Dropped) => allowed.push((0, Attention::Dropped)),
        None => {}
    }
    if let (true, Some(question)) = (live, &facts.asks) {
        allowed.push((
            1,
            Attention::Asks {
                question: question.clone(),
            },
        ));
    }
    if live {
        allowed.push((2, Attention::Working { turn: facts.turn }));
    }
    if let Some(files) = &facts.main_conflicts {
        allowed.push((
            3,
            Attention::ConflictsOnMain {
                files: files.clone(),
            },
        ));
    }
    if facts.status == Status::Interrupted {
        allowed.push((4, Attention::Interrupted));
    }
    if facts.status == Status::Failed {
        allowed.push((5, Attention::Failed));
    }
    if let (true, Some(queued)) = (stopped, facts.queued) {
        allowed.push((6, Attention::Queued(queued)));
    }
    if stopped && !conflicts.is_empty() {
        allowed.push((7, Attention::WouldConflict { files: conflicts }));
    }
    if stopped && changes > 0 {
        allowed.push((8, Attention::ReadyToLand { changes }));
    }
    allowed
}

/// A run's attention is the most pressing state its facts allow: landed
/// or dropped over everything, a question over work, work over conflicts
/// left on main, those over a cut-off or failed run, that over a place in
/// the landing queue, and that over what landing it would do, a conflict
/// over a clean landing.
#[hegel::test(test_cases = 500)]
fn attention_is_the_most_pressing_state_the_facts_allow(tc: TestCase) {
    let facts = tc.draw(facts().print_as_debug());
    let expected = allowed(&facts)
        .into_iter()
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, attention)| attention)
        .unwrap();
    let attention = Attention::of(&facts);
    assert_eq!(attention, expected);
    // The repository's pill counts the chats that ask, would conflict,
    // are ready to land, wait in the queue for a confirmation, or hold
    // conflicts on main: nothing else.
    assert_eq!(
        attention.needs_you(),
        matches!(
            expected,
            Attention::Asks { .. }
                | Attention::WouldConflict { .. }
                | Attention::ReadyToLand { .. }
                | Attention::ConflictsOnMain { .. }
        ) || expected
            == Attention::Queued(Queued {
                position: facts.queued.map_or(0, |q| q.position),
                needs_confirmation: true,
            })
    );
}

/// Whatever a run's facts and status, its row has one icon, and the
/// icon agrees with what the run needs: a run that needs the person
/// never shows the quiet check or the working icon, a live run never
/// shows a stopped one, and a run that landed shows the quiet check.
#[hegel::test(test_cases = 500)]
fn every_run_has_one_icon_that_agrees_with_its_attention(tc: TestCase) {
    use heiko_agent::event::{LimitKind, StopReason};
    use heiko_ui_kit::{assets::State, theme::Tone};
    use heiko_ui_remote::{attention::run_state, view::RunStatus};

    let facts = tc.draw(facts().print_as_debug());
    let status = match facts.status {
        Status::Live => tc.draw(
            gs::sampled_from(vec![RunStatus::Planning, RunStatus::Running])
                .print_as_debug(),
        ),
        Status::Interrupted => RunStatus::Interrupted,
        Status::Failed => RunStatus::Finished(StopReason::Error("x".into())),
        Status::Stopped => RunStatus::Finished(
            tc.draw(
                gs::sampled_from(vec![
                    StopReason::Stop,
                    StopReason::Cancelled,
                    StopReason::Limit(LimitKind::Turns),
                    StopReason::Limit(LimitKind::Tokens),
                ])
                .print_as_debug(),
            ),
        ),
    };
    let goal = tc.draw(
        gs::sampled_from(vec![
            None,
            Some(Tone::Good),
            Some(Tone::Danger),
            Some(Tone::Warn),
        ])
        .print_as_debug(),
    );
    let attention = Attention::of(&facts);
    let icon = run_state(&attention, &status, goal);
    if attention.needs_you() {
        assert!(
            matches!(icon, State::Asks | State::ReadyToLand | State::Failing),
            "{attention:?} shows {icon:?}"
        );
    }
    if facts.ending.is_none() && facts.status == Status::Live {
        assert!(
            matches!(icon, State::Working | State::Asks),
            "a live run shows {icon:?}"
        );
    } else {
        assert_ne!(icon, State::Working, "{attention:?} is not at work");
    }
    if attention == Attention::Landed {
        assert_eq!(icon, State::Idle);
    }
    // The states a row never shows: they belong to rules and goals.
    assert!(
        !matches!(
            icon,
            State::Cap | State::Held | State::Flagged | State::Goal
        ),
        "{icon:?}"
    );
}

/// A run's status says where it is: a cut-off run by its own status, and
/// an error, whatever its words, is a failure.
#[test]
fn a_run_status_reads_as_where_it_is() {
    use heiko_agent::event::StopReason;
    use heiko_ui_remote::view::RunStatus;
    assert_eq!(Status::of(&RunStatus::Planning), Status::Live);
    assert_eq!(Status::of(&RunStatus::Running), Status::Live);
    assert_eq!(Status::of(&RunStatus::Interrupted), Status::Interrupted);
    assert_eq!(
        Status::of(&RunStatus::Finished(StopReason::Error(
            "interrupted: heiko closed during the run".into()
        ))),
        Status::Failed
    );
    for stop in [StopReason::Stop, StopReason::Cancelled] {
        assert_eq!(Status::of(&RunStatus::Finished(stop)), Status::Stopped);
    }
}
