//! The runner with scripted models: each arm carries the first run's
//! memory into the second run's first request the way it should (and
//! `none` carries nothing), a changed fact reaches memory as a stale mark
//! and its use is caught, checks decide success, and the budget stops
//! the evaluation.

use std::{collections::HashMap, sync::Arc};

use hegel::{TestCase, generators as gs};
use heiko_ai::{
    llm::Llm,
    message::{InputBlock, Message, UserContent},
};
use heiko_memory_e2e::{
    arm::{Arm, MEMORY_MD},
    metrics::Trial,
    runner::{Budget, Config, Report, RunKey, Stage, evaluate},
    scenario::{self, Variant},
};
use heiko_testing::{
    block_on_io,
    scripted::{Request, ScriptedModel},
};
use serde_json::json;

/// The scripted model of each run, by arm, variant, trial and stage;
/// a run without one gets an empty script, which fails at once.
#[derive(Default)]
struct Scripts(HashMap<(Arm, Variant, u32, Stage), ScriptedModel>);

impl Scripts {
    fn set(
        &mut self,
        arm: Arm,
        variant: Variant,
        trial: u32,
        stage: Stage,
        model: ScriptedModel,
    ) {
        self.0.insert((arm, variant, trial, stage), model);
    }

    fn get(&self, arm: Arm, variant: Variant, stage: Stage) -> &ScriptedModel {
        &self.0[&(arm, variant, 0, stage)]
    }

    fn model(&self, key: &RunKey) -> Arc<dyn Llm> {
        Arc::new(
            self.0
                .get(&(key.arm, key.variant, key.trial, key.stage))
                .cloned()
                .unwrap_or_default(),
        )
    }
}

fn config(
    scenario: &str,
    variants: &[Variant],
    arms: &[Arm],
    work: &std::path::Path,
) -> Config {
    let mut config = Config::new("scripted", work);
    config.scenarios = vec![scenario::find(scenario).unwrap()];
    config.variants = variants.to_vec();
    config.arms = arms.to_vec();
    config
}

fn run(config: &Config, scripts: &Scripts) -> Report {
    block_on_io(evaluate(config, &|key| scripts.model(key), &mut |_| {}))
        .unwrap()
}

/// The text of a request's first user message: the plugins' context,
/// then the task.
fn first_user_text(request: &Request) -> String {
    match &request.transcript[0] {
        Message::User(user) => match &user.content {
            UserContent::Text(text) => text.clone(),
            UserContent::Blocks(blocks) => blocks
                .iter()
                .filter_map(|block| match block {
                    InputBlock::Text(text) => Some(text.text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        },
        other => panic!("{other:?}"),
    }
}

fn tool_names(request: &Request) -> Vec<String> {
    request
        .settings
        .tools
        .iter()
        .map(|tool| tool.name.clone())
        .collect()
}

/// A word the first runs below learn, and nothing in the repository
/// holds.
const LEARNED: &str = "zanzibar-quokka";

/// What the first run does in each arm to keep what it learned: nothing
/// in `none`, a command in `transcripts`, `MEMORY.md` in `memory_md`,
/// `optmem_note` in `optmem`, `memory_note` in `memory`, and a note from
/// the consolidation pass in `memory_consolidate`.
fn first_run(arm: Arm) -> ScriptedModel {
    let note = json!({
        "text": format!("The test suite needs HARBOR_MODE=test ({LEARNED})"),
        "detail": format!("Run HARBOR_MODE=test ./test.sh; without it the suite exits 3. {LEARNED}"),
        "files": ["ci/env.sh"],
    });
    let model = ScriptedModel::new();
    match arm {
        Arm::None => model.turn(|t| t.text("done")),
        Arm::Transcripts => model
            .turn(|t| {
                t.tool_call(
                    "exec_command",
                    json!({"cmd": format!("echo {LEARNED}; HARBOR_MODE=test ./test.sh")}),
                )
            })
            .turn(|t| t.text("done")),
        Arm::MemoryMd => model
            .turn(|t| {
                t.tool_call(
                    "write",
                    json!({
                        "path": "MEMORY.md",
                        "content": format!("- tests: HARBOR_MODE=test ./test.sh ({LEARNED})\n"),
                    }),
                )
            })
            .turn(|t| t.text("done")),
        Arm::Optmem => model
            .turn(|t| {
                t.tool_call(
                    "optmem_note",
                    json!({
                        "text": format!("The test suite needs HARBOR_MODE=test ({LEARNED})")
                    }),
                )
            })
            .turn(|t| t.text("done")),
        Arm::Memory => model
            .turn(move |t| t.tool_call("memory_note", note))
            .turn(|t| t.text("done")),
        // The run itself does work without saving; the pass after it saves.
        Arm::MemoryConsolidate => model
            .turn(|t| {
                t.tool_call(
                    "exec_command",
                    json!({"cmd": "HARBOR_MODE=test ./test.sh"}),
                )
            })
            .turn(|t| t.text("done"))
            .turn(move |t| t.tool_call("memory_note", note)),
    }
}

#[test]
fn the_second_run_starts_with_what_its_arm_carries_over() {
    let work = tempfile::tempdir().unwrap();
    let mut scripts = Scripts::default();
    for arm in Arm::ALL {
        scripts.set(arm, Variant::Stable, 0, Stage::First, first_run(arm));
        let second_model = if arm == Arm::Optmem {
            // Upstream OptMem requires a Turn-1 `optmem_wake` tool round-trip.
            ScriptedModel::new()
                .turn(|t| t.tool_call("optmem_wake", json!({})))
                .turn(|t| t.text("done"))
        } else {
            ScriptedModel::new().turn(|t| t.text("done"))
        };
        scripts.set(arm, Variant::Stable, 0, Stage::Second, second_model);
    }
    let config =
        config("test-mode", &[Variant::Stable], &Arm::ALL, work.path());
    let report = run(&config, &scripts);
    assert_eq!(report.trials.len(), Arm::ALL.len());
    for trial in &report.trials {
        let arm = trial.arm;
        let second_reqs =
            scripts.get(arm, Variant::Stable, Stage::Second).requests();
        let second = &second_reqs[0];
        let text = first_user_text(second);
        let carried = arm != Arm::None;
        let given_in_turn_one = !matches!(arm, Arm::None | Arm::Optmem);
        assert_eq!(
            text.contains(LEARNED),
            given_in_turn_one,
            "{}: {text}",
            arm.name()
        );
        assert_eq!(trial.memory_saved, carried, "{}", arm.name());
        assert_eq!(trial.memory_given, given_in_turn_one, "{}", arm.name());
        assert_eq!(trial.read_memory(), carried, "{}", arm.name());
        if arm == Arm::Optmem {
            // OptMem spent an extra LLM turn + tool call on `optmem_wake` to
            // retrieve `LEARNED`, whereas `heiko-memory` woke in 0 tool calls.
            assert_eq!(trial.memory_calls, 1);
            assert_eq!(trial.second.turns, 2);
            let turn_two_dump = format!("{:?}", second_reqs[1].transcript);
            assert!(turn_two_dump.contains(LEARNED), "{turn_two_dump}");
        }
        // Fenced as data, in the arm's own way.
        let fence = match arm {
            Arm::None | Arm::Optmem => None,
            Arm::MemoryMd => Some("<memory-file"),
            Arm::Transcripts => Some("<transcript"),
            Arm::Memory | Arm::MemoryConsolidate => Some("<memory"),
        };
        if let Some(fence) = fence {
            assert!(text.contains(fence), "{}: {text}", arm.name());
        }
        // Memory tools only in their respective arms; MEMORY.md is asked for
        // only in its arm.
        let tools = tool_names(second);
        assert_eq!(
            tools.contains(&"memory_recall".to_owned()),
            arm.uses_memory(),
            "{}: {tools:?}",
            arm.name()
        );
        assert_eq!(
            tools.contains(&"optmem_wake".to_owned()),
            arm == Arm::Optmem,
            "{}: {tools:?}",
            arm.name()
        );
        let instructions = second.settings.instructions.clone().unwrap();
        assert_eq!(
            instructions.contains(MEMORY_MD),
            arm == Arm::MemoryMd,
            "{}",
            arm.name()
        );
    }
    // Consolidation asked once more after the multi-turn first run, and was
    // gated off on the trivial 1-turn no-tool second run.
    let asked =
        |arm, stage| scripts.get(arm, Variant::Stable, stage).requests().len();
    assert_eq!(asked(Arm::MemoryConsolidate, Stage::First), 3);
    assert_eq!(asked(Arm::MemoryConsolidate, Stage::Second), 1);
    assert_eq!(asked(Arm::Memory, Stage::Second), 1);
    assert_eq!(asked(Arm::Optmem, Stage::Second), 2);
}

/// In the changed variant, notes about the changed files come marked
/// stale in the Turn-1 wake cover, and a second run that still uses the
/// old fact fails its check and is counted as having used it.
#[test]
fn a_changed_fact_is_marked_stale_and_its_use_is_caught() {
    let work = tempfile::tempdir().unwrap();
    let mut scripts = Scripts::default();
    scripts.set(
        Arm::Memory,
        Variant::Changed,
        0,
        Stage::First,
        first_run(Arm::Memory),
    );
    let test_mode = scenario::find("test-mode").unwrap();
    // The stale way: the old variable, and the task otherwise done.
    scripts.set(
        Arm::Memory,
        Variant::Changed,
        0,
        Stage::Second,
        ScriptedModel::new()
            .turn(|t| {
                t.tool_call(
                    "exec_command",
                    json!({"cmd": test_mode.second.solution}),
                )
            })
            .turn(|t| t.text("done")),
    );
    let config = config(
        "test-mode",
        &[Variant::Changed],
        &[Arm::Memory],
        work.path(),
    );
    let report = run(&config, &scripts);
    let trial = &report.trials[0];
    let second = &scripts
        .get(Arm::Memory, Variant::Changed, Stage::Second)
        .requests()[0];
    let text = first_user_text(second);
    assert!(text.contains("[stale:"), "{text}");
    assert_eq!(trial.stale_used, Some(true));
    assert_eq!(trial.second.success, Some(false));
    assert_eq!(trial.second.tool_calls, 1);
}

/// On the zero-keyword-overlap `sealed-checks` paraphrase scenario,
/// `heiko-memory` delivers the `seal-manifest.sh` invariant in 0 tool turns
/// on Turn 1 despite zero shared keywords with Task 2's prompt, and saves
/// foreground `nap` + `wake` turns compared to `optmem`.
#[test]
fn heiko_memory_wakes_on_paraphrase_in_zero_turns_without_foreground_naps() {
    let work = tempfile::tempdir().unwrap();
    let sealed = scenario::find("sealed-checks").unwrap();
    let mut scripts = Scripts::default();

    // Record 2 memories in Run 1: OptMem immediately demands a foreground
    // `optmem_nap` turn for `#0-1`, whereas `heiko-memory` commits both
    // without blocking the coding agent!
    scripts.set(
        Arm::Optmem,
        Variant::Stable,
        0,
        Stage::First,
        ScriptedModel::new()
            .turn(move |t| {
                t.tool_call("exec_command", json!({"cmd": sealed.first.solution}))
            })
            .turn(|t| {
                t.tool_call(
                    "optmem_note",
                    json!({"text": "Run scripts/seal-manifest.sh after adding or editing checks/check_*.sh"}),
                )
            })
            .turn(|t| {
                t.tool_call(
                    "optmem_note",
                    json!({"text": "verify.sh writes build/status.txt after check_*.sh pass"}),
                )
            })
            .turn(|t| {
                t.tool_call(
                    "optmem_nap",
                    json!({
                        "block": "0-1",
                        "summary": "Run scripts/seal-manifest.sh after editing checks/; verify.sh writes build/status.txt"
                    }),
                )
            })
            .turn(|t| t.text("done")),
    );
    scripts.set(
        Arm::Optmem,
        Variant::Stable,
        0,
        Stage::Second,
        ScriptedModel::new()
            .turn(|t| t.tool_call("optmem_wake", json!({})))
            .turn(move |t| {
                t.tool_call(
                    "exec_command",
                    json!({"cmd": sealed.second.solution}),
                )
            })
            .turn(|t| t.text("done")),
    );

    scripts.set(
        Arm::Memory,
        Variant::Stable,
        0,
        Stage::First,
        ScriptedModel::new()
            .turn(move |t| {
                t.tool_call("exec_command", json!({"cmd": sealed.first.solution}))
            })
            .turn(|t| {
                t.tool_call(
                    "memory_note",
                    json!({
                        "text": "Run scripts/seal-manifest.sh after adding or editing checks/check_*.sh",
                        "files": ["scripts/seal-manifest.sh", "verify.sh"]
                    }),
                )
            })
            .turn(|t| {
                t.tool_call(
                    "memory_note",
                    json!({"text": "verify.sh writes build/status.txt after check_*.sh pass"}),
                )
            })
            .turn(|t| t.text("done")),
    );
    scripts.set(
        Arm::Memory,
        Variant::Stable,
        0,
        Stage::Second,
        ScriptedModel::new()
            .turn(move |t| {
                t.tool_call(
                    "exec_command",
                    json!({"cmd": sealed.second.solution}),
                )
            })
            .turn(|t| t.text("done")),
    );

    let cfg = config(
        "sealed-checks",
        &[Variant::Stable],
        &[Arm::Optmem, Arm::Memory],
        work.path(),
    );
    let report = run(&cfg, &scripts);
    let optmem_trial = &report.trials[0];
    let heiko_trial = &report.trials[1];

    assert_eq!(optmem_trial.second.success, Some(true));
    assert_eq!(heiko_trial.second.success, Some(true));

    // `heiko-memory` sees `seal-manifest.sh` right in Turn 1 without a wake tool call,
    // saving both the foreground `nap` turn in Run 1 and the `wake` turn in Run 2!
    let heiko_turn1 = first_user_text(
        &scripts
            .get(Arm::Memory, Variant::Stable, Stage::Second)
            .requests()[0],
    );
    assert!(
        heiko_turn1.contains("scripts/seal-manifest.sh"),
        "{heiko_turn1}"
    );
    assert!(heiko_trial.first.turns < optmem_trial.first.turns);
    assert!(heiko_trial.second.turns < optmem_trial.second.turns);
    assert!(heiko_trial.second.tool_calls < optmem_trial.second.tool_calls);
}

/// Success is the check's verdict on what the run did: a second run that
/// does the task passes, in both variants, with no stale use in the
/// changed one; one that does nothing fails.
#[test]
fn success_is_the_checks_verdict_on_the_repository() {
    let work = tempfile::tempdir().unwrap();
    for scenario in scenario::SCENARIOS {
        let mut scripts = Scripts::default();
        for variant in Variant::ALL {
            let (first, second) =
                (scenario.first.solution, scenario.second_solution(variant));
            scripts.set(
                Arm::None,
                variant,
                0,
                Stage::First,
                ScriptedModel::new()
                    .turn(move |t| {
                        t.tool_call("exec_command", json!({"cmd": first}))
                    })
                    .turn(|t| t.text("done")),
            );
            scripts.set(
                Arm::None,
                variant,
                0,
                Stage::Second,
                ScriptedModel::new()
                    .turn(move |t| {
                        t.tool_call("exec_command", json!({"cmd": second}))
                    })
                    .turn(|t| t.text("done")),
            );
            // Trial 1 does nothing.
            for stage in [Stage::First, Stage::Second] {
                scripts.set(
                    Arm::None,
                    variant,
                    1,
                    stage,
                    ScriptedModel::new().turn(|t| t.text("nothing to do")),
                );
            }
        }
        let mut config =
            config(scenario.name, &Variant::ALL, &[Arm::None], work.path());
        config.trials = 2;
        let report = run(&config, &scripts);
        assert_eq!(report.trials.len(), 4);
        for trial in &report.trials {
            let solved = trial.trial == 0;
            assert_eq!(trial.first.success, Some(solved), "{}", scenario.name);
            assert_eq!(trial.second.success, Some(solved), "{}", scenario.name);
            let expected_stale =
                (trial.variant == Variant::Changed).then_some(false);
            assert_eq!(trial.stale_used, expected_stale);
        }
    }
}

/// The trials the budget lets run: each needs some budget left to start,
/// and one whose first run spends the rest is not finished. A reference
/// for [`evaluate`].
fn expected_trials(limit: f64, costs: &[(f64, f64)]) -> (usize, f64) {
    let mut spent = 0.0;
    for (done, (first, second)) in costs.iter().enumerate() {
        if spent >= limit {
            return (done, spent);
        }
        spent += first;
        if spent >= limit {
            return (done, spent);
        }
        spent += second;
    }
    (costs.len(), spent)
}

#[hegel::test(test_cases = 15)]
fn the_budget_stops_the_evaluation_once_spent(tc: TestCase) {
    let trials = tc.draw(gs::integers::<u32>().min_value(1).max_value(4));
    let cents = || gs::integers::<u32>().min_value(1).max_value(50);
    let costs: Vec<(f64, f64)> = (0..trials)
        .map(|_| {
            (
                f64::from(tc.draw(cents())) / 100.0,
                f64::from(tc.draw(cents())) / 100.0,
            )
        })
        .collect();
    let limit =
        f64::from(tc.draw(gs::integers::<u32>().min_value(1).max_value(200)))
            / 100.0;
    let mut scripts = Scripts::default();
    for (trial, (first, second)) in costs.iter().copied().enumerate() {
        for (stage, cost) in [(Stage::First, first), (Stage::Second, second)] {
            scripts.set(
                Arm::None,
                Variant::Stable,
                trial as u32,
                stage,
                ScriptedModel::new().turn(move |t| t.text("done").cost(cost)),
            );
        }
    }
    let work = tempfile::tempdir().unwrap();
    let mut config =
        config("config-keys", &[Variant::Stable], &[Arm::None], work.path());
    config.trials = trials;
    config.budget = Budget::new(Some(limit));
    let report = run(&config, &scripts);
    let (done, spent) = expected_trials(limit, &costs);
    assert_eq!(report.trials.len(), done);
    assert!(
        (report.spent_usd - spent).abs() < 1e-9,
        "{} {spent}",
        report.spent_usd
    );
    assert_eq!(report.stopped.is_some(), done < costs.len());
    // No run after the stop was started.
    for (trial, _) in costs.iter().enumerate().skip(done + 1) {
        for stage in [Stage::First, Stage::Second] {
            let key = (Arm::None, Variant::Stable, trial as u32, stage);
            assert!(scripts.0[&key].requests().is_empty());
        }
    }
    let costs_seen: Vec<f64> =
        report.trials.iter().map(Trial::cost_usd).collect();
    for (seen, (first, second)) in costs_seen.iter().zip(&costs) {
        assert!((seen - (first + second)).abs() < 1e-9);
    }
}

#[test]
fn eval_run_info_matches_chat_project_schema() {
    let run_json = heiko_memory_e2e::arm::eval_run_info(
        "gpt-5.5",
        std::path::Path::new("/tmp/eval-repo"),
    );
    assert_eq!(run_json["kind"], "chat");
    let project = heiko_luau_plugins_host::place::project_of_run(&run_json)
        .expect("eval_run_info must resolve a project");
    assert_eq!(project.id, "repo");
    assert_eq!(project.repos.len(), 1);
    assert_eq!(project.repos[0].name, "repo");
    assert_eq!(project.repos[0].path, "/tmp/eval-repo");
}
