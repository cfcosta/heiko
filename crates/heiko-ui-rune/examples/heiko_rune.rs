//! Runnable Heiko Rune shell demo.
//!
//! Run interactively with `cargo run --release -p heiko-ui-rune --example heiko_rune`,
//! or render a headless PNG snapshot with:
//! `cargo run --release -p heiko-ui-rune --example heiko_rune -- --snap /tmp/heiko-rune-run.png --scene run`

#![forbid(unsafe_code)]

use heiko_ui_data::theme::ToolKind;
use heiko_ui_kit_rune::assets::with_heiko_fonts;
use heiko_ui_rune::{
    InboxItem,
    ProjectSummary,
    RepoEntry,
    RunStatus,
    RunSummary,
    RuneShellState,
    ShellAction,
    ShellRoute,
    SpineStep,
    SpineStepState,
    TranscriptItem,
    handle_key,
    view,
};
use rune::AppSpec;

fn init_sample() -> RuneShellState {
    let mut state = RuneShellState::sample();
    state.selected_project = Some("heiko-agent".to_owned());
    state.projects = vec![
        ProjectSummary {
            id: "heiko-agent".to_owned(),
            name: "heiko-agent".to_owned(),
            repo_count: 2,
            active_runs: 6,
        },
        ProjectSummary {
            id: "docs".to_owned(),
            name: "docs".to_owned(),
            repo_count: 1,
            active_runs: 0,
        },
        ProjectSummary {
            id: "home".to_owned(),
            name: "home".to_owned(),
            repo_count: 1,
            active_runs: 0,
        },
    ];
    state.repositories = vec![
        RepoEntry {
            id: heiko_ui_plugin::RepoId("heiko-agent".to_owned()),
            name: "heiko-agent".to_owned(),
            branch: "main".to_owned(),
            changed_files: 3,
        },
        RepoEntry {
            id: heiko_ui_plugin::RepoId("heiko-plugins".to_owned()),
            name: "heiko-plugins".to_owned(),
            branch: "main".to_owned(),
            changed_files: 0,
        },
    ];
    state.runs = vec![
        RunSummary {
            id: "run-1".to_owned(),
            parent_id: None,
            project_id: "heiko-agent".to_owned(),
            title: "retry-after".to_owned(),
            status: RunStatus::Running,
            needs_attention: false,
            model: "gpt-6.2-sol".to_owned(),
            repository: "heiko-agent".to_owned(),
            branch: "retry-after".to_owned(),
            tokens_used: 184_200,
            token_budget: 1_000_000,
            transcript: vec![
                TranscriptItem::User {
                    id: "m-1".to_owned(),
                    author: "you".to_owned(),
                    body: "Add jitter on top of the Retry-After hint and verify backoff tests.".to_owned(),
                },
                TranscriptItem::Step {
                    id: "s-1".to_owned(),
                    step: SpineStep {
                        index: 1,
                        kind: ToolKind::Look,
                        verb: "read".to_owned(),
                        subject: "crates/heiko-provider/src/retry.rs".to_owned(),
                        receipt: "212 lines".to_owned(),
                        state: SpineStepState::Done,
                    },
                },
                TranscriptItem::Step {
                    id: "s-2".to_owned(),
                    step: SpineStep {
                        index: 2,
                        kind: ToolKind::Change,
                        verb: "write".to_owned(),
                        subject: "crates/heiko-provider/src/retry.rs".to_owned(),
                        receipt: "+48 -12".to_owned(),
                        state: SpineStepState::Done,
                    },
                },
                TranscriptItem::Step {
                    id: "s-3".to_owned(),
                    step: SpineStep {
                        index: 3,
                        kind: ToolKind::Run,
                        verb: "exec".to_owned(),
                        subject: "cargo nextest run --release -p heiko-provider".to_owned(),
                        receipt: "52 passed".to_owned(),
                        state: SpineStepState::Done,
                    },
                },
                TranscriptItem::Assistant {
                    id: "m-2".to_owned(),
                    agent: "heiko".to_owned(),
                    body: "Added bounded decorrelated jitter above the server Retry-After hint and verified all 52 retry tests pass.".to_owned(),
                },
            ],
        },
        RunSummary {
            id: "run-backoff".to_owned(),
            parent_id: Some("run-1".to_owned()),
            project_id: "heiko-agent".to_owned(),
            title: "backoff, fork".to_owned(),
            status: RunStatus::Done,
            needs_attention: false,
            model: "gpt-6.2-sol".to_owned(),
            repository: "heiko-agent".to_owned(),
            branch: "backoff-fork".to_owned(),
            tokens_used: 41_000,
            token_budget: 1_000_000,
            transcript: vec![],
        },
        RunSummary {
            id: "run-jitter".to_owned(),
            parent_id: None,
            project_id: "heiko-agent".to_owned(),
            title: "rotation-jitter".to_owned(),
            status: RunStatus::Done,
            needs_attention: true,
            model: "gpt-6.2-sol".to_owned(),
            repository: "heiko-agent".to_owned(),
            branch: "rotation-jitter".to_owned(),
            tokens_used: 88_000,
            token_budget: 1_000_000,
            transcript: vec![],
        },
        RunSummary {
            id: "run-plugin-docs".to_owned(),
            parent_id: None,
            project_id: "heiko-agent".to_owned(),
            title: "plugin-docs".to_owned(),
            status: RunStatus::Waiting,
            needs_attention: true,
            model: "gpt-6.2-sol".to_owned(),
            repository: "heiko-agent".to_owned(),
            branch: "plugin-docs".to_owned(),
            tokens_used: 62_400,
            token_budget: 1_000_000,
            transcript: vec![
                TranscriptItem::User {
                    id: "pd-1".to_owned(),
                    author: "you".to_owned(),
                    body: "Document the Luau plugin hooks and manifest schema in docs/reference/.".to_owned(),
                },
                TranscriptItem::Step {
                    id: "pd-2".to_owned(),
                    step: SpineStep {
                        index: 1,
                        kind: ToolKind::Look,
                        verb: "read".to_owned(),
                        subject: "docs/reference/plugins.md".to_owned(),
                        receipt: "212 lines".to_owned(),
                        state: SpineStepState::Done,
                    },
                },
                TranscriptItem::Step {
                    id: "pd-3".to_owned(),
                    step: SpineStep {
                        index: 2,
                        kind: ToolKind::Look,
                        verb: "read".to_owned(),
                        subject: "crates/heiko-plugins/src/hooks.rs".to_owned(),
                        receipt: "140 lines".to_owned(),
                        state: SpineStepState::Done,
                    },
                },
                TranscriptItem::Step {
                    id: "pd-4".to_owned(),
                    step: SpineStep {
                        index: 3,
                        kind: ToolKind::Look,
                        verb: "read".to_owned(),
                        subject: "crates/heiko-plugins/src/manifest.rs".to_owned(),
                        receipt: "88 lines".to_owned(),
                        state: SpineStepState::Done,
                    },
                },
                TranscriptItem::Step {
                    id: "pd-5".to_owned(),
                    step: SpineStep {
                        index: 4,
                        kind: ToolKind::People,
                        verb: "ask".to_owned(),
                        subject: "hooks.rs and plugins.md disagree on two hooks. Which should the reference follow?".to_owned(),
                        receipt: String::new(),
                        state: SpineStepState::WaitsOnYou,
                    },
                },
            ],
        },
        RunSummary {
            id: "run-mutants".to_owned(),
            parent_id: None,
            project_id: "heiko-agent".to_owned(),
            title: "mutants-triage".to_owned(),
            status: RunStatus::Done,
            needs_attention: true,
            model: "gpt-6.2-sol".to_owned(),
            repository: "heiko-agent".to_owned(),
            branch: "mutants-triage".to_owned(),
            tokens_used: 95_000,
            token_budget: 1_000_000,
            transcript: vec![],
        },
        RunSummary {
            id: "run-lane-audit".to_owned(),
            parent_id: None,
            project_id: "heiko-agent".to_owned(),
            title: "lane-audit".to_owned(),
            status: RunStatus::Failed,
            needs_attention: true,
            model: "gpt-6.2-sol".to_owned(),
            repository: "heiko-agent".to_owned(),
            branch: "lane-audit".to_owned(),
            tokens_used: 120_000,
            token_budget: 1_000_000,
            transcript: vec![],
        },
    ];
    state.inbox = vec![
        InboxItem {
            id: "in-1".to_owned(),
            run_id: "run-plugin-docs".to_owned(),
            project_id: "heiko".to_owned(),
            title: "plugin-docs".to_owned(),
            summary: "hooks.rs and plugins.md disagree on two hooks..."
                .to_owned(),
            status: RunStatus::Waiting,
        },
        InboxItem {
            id: "in-2".to_owned(),
            run_id: "run-lane-audit".to_owned(),
            project_id: "heiko".to_owned(),
            title: "lane-audit".to_owned(),
            summary: "The goal is not met, 2 of 2 continuations used"
                .to_owned(),
            status: RunStatus::Failed,
        },
        InboxItem {
            id: "in-3".to_owned(),
            run_id: "run-jitter".to_owned(),
            project_id: "heiko".to_owned(),
            title: "rotation-jitter".to_owned(),
            summary: "52 of 52 tests passed".to_owned(),
            status: RunStatus::Done,
        },
        InboxItem {
            id: "in-4".to_owned(),
            run_id: "run-mutants".to_owned(),
            project_id: "heiko".to_owned(),
            title: "mutants-triage".to_owned(),
            summary: "Goal met at check 2".to_owned(),
            status: RunStatus::Done,
        },
    ];

    state.apply(ShellAction::Navigate(ShellRoute::Run("run-1".to_owned())));
    state
}

fn default_window_size() -> (f32, f32) {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--scene" && args.next().as_deref() == Some("phone") {
            return (390.0, 844.0);
        }
        if arg == "--scene=phone" {
            return (390.0, 844.0);
        }
    }
    (1440.0, 900.0)
}

fn main() {
    let spec = with_heiko_fonts(AppSpec::<RuneShellState> {
        scenes: &[
            ("inbox", |s| {
                s.apply(ShellAction::Navigate(ShellRoute::Inbox));
                s.back_stack.clear();
            }),
            ("new_run", |s| {
                s.apply(ShellAction::Navigate(ShellRoute::NewRun));
                s.back_stack.clear();
            }),
            ("run", |s| {
                s.apply(ShellAction::Navigate(ShellRoute::Run(
                    "run-1".to_owned(),
                )));
                s.back_stack.clear();
            }),
            ("phone", |s| {
                s.apply(ShellAction::Resize(390.0));
                s.apply(ShellAction::Navigate(ShellRoute::Inbox));
                s.back_stack.clear();
            }),
            ("search", |s| {
                s.apply(ShellAction::OpenSearch);
            }),
            ("slash", |s| {
                s.apply(ShellAction::Navigate(ShellRoute::NewRun));
                s.set_composer_text("/g");
            }),
        ],
        on_key: Some(handle_key),
        ..AppSpec::new("heiko", default_window_size(), init_sample, view)
    });
    rune::run(spec);
}
