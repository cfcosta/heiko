//! Runnable Heiko Rune shell demo.
//!
//! Run interactively with `cargo run --release -p heiko-ui-rune --example heiko_rune`,
//! or render a headless PNG snapshot with:
//! `cargo run --release -p heiko-ui-rune --example heiko_rune -- --snap /tmp/heiko-rune-run.png --scene run`

#![forbid(unsafe_code)]

use heiko_agent::{
    event::{RunEvent, StopReason},
    tool::RunId,
};
use heiko_crdt::dot::ReplicaId;
use heiko_ui_kit_rune::assets::with_heiko_fonts;
use heiko_ui_plugin::ProjectId;
use heiko_ui_rune::{
    RuneShellState,
    ShellAction,
    ShellRoute,
    handle_key,
    view,
};
use heiko_ui_state::{
    catalog::{Catalog, Project, Repo},
    models::{ModelOption, Models},
    route::Route,
    update::HostUpdate,
    view::{Item, Origin, RunStatus, RunView, ToolCard, ToolState},
    workspace::headless::HeadlessWorkspace,
};
use rune::AppSpec;

fn init_sample() -> RuneShellState {
    let repos = vec![
        Repo {
            trunk: Some("main".into()),
            open_prs: 3,
            ..Repo::new("heiko-agent", "/sample/heiko-agent")
        },
        Repo::new("heiko-plugins", "/sample/heiko-plugins")
            .in_project("heiko-agent"),
        Repo::new("docs", "/sample/docs"),
        Repo::new("home", "/sample/home"),
    ];
    let catalog = Catalog {
        agent: "heiko".into(),
        projects: vec![
            Project::new(
                "heiko-agent",
                "heiko-agent",
                [repos[0].id.clone(), repos[1].id.clone()],
            ),
            Project::new("docs", "docs", [repos[2].id.clone()]),
            Project::new("home", "home", [repos[3].id.clone()]),
        ],
        repos,
        open_projects: vec![ProjectId("heiko-agent".into())],
        models: Models {
            options: vec![ModelOption {
                id: "gpt-6.2-sol".into(),
                name: Some("GPT-6.2 Sol".into()),
                context: 1_000_000,
                reasoning: false,
                efforts: Vec::new(),
                speeds: Vec::new(),
                provider: "heiko-chatgpt".into(),
                provider_label: "ChatGPT plan".into(),
                tier: None,
            }],
            ..Models::default()
        },
        ..Catalog::default()
    };
    let mut run =
        sample_run("run-1", "retry-after", 184_200, RunStatus::Running);
    run.items = vec![
        Item::User("Add jitter on top of the Retry-After hint and verify backoff tests.".into()),
        tool("s-1", "read", "crates/heiko-provider/src/retry.rs", "212 lines"),
        tool("s-2", "write", "crates/heiko-provider/src/retry.rs", "+48 -12"),
        tool("s-3", "exec", "cargo nextest run --release -p heiko-provider", "52 passed"),
        Item::Text("Added bounded decorrelated jitter above the server Retry-After hint and verified all 52 retry tests pass.".into()),
    ];
    let done = RunStatus::Finished(StopReason::Stop);
    let fork = sample_run("run-backoff", "backoff, fork", 41_000, done.clone())
        .with_origin(Origin::Fork {
            from: run.id.clone(),
            turn: 1,
        });
    let mut docs = sample_run(
        "run-plugin-docs",
        "plugin-docs",
        62_400,
        RunStatus::Running,
    );
    docs.items = vec![
        Item::User("Document the Luau plugin hooks and manifest schema in docs/reference/.".into()),
        tool("pd-2", "read", "docs/reference/plugins.md", "212 lines"),
        tool("pd-3", "read", "crates/heiko-plugins/src/hooks.rs", "140 lines"),
        tool("pd-4", "read", "crates/heiko-plugins/src/manifest.rs", "88 lines"),
    ];
    let goal_error = "The goal is not met, 2 of 2 continuations used";
    let history = vec![
        run,
        fork,
        sample_run("run-jitter", "rotation-jitter", 88_000, done.clone()),
        docs,
        sample_run("run-mutants", "mutants-triage", 95_000, done),
        sample_run(
            "run-lane-audit",
            "lane-audit",
            120_000,
            RunStatus::Finished(StopReason::Error(goal_error.into())),
        ),
    ];

    let mut workspace = HeadlessWorkspace::new(ReplicaId::random());
    workspace.apply(&HostUpdate::Catalog(Box::new(catalog)), 0);
    workspace.apply(&HostUpdate::History(history), 0);
    for (id, reply) in [
        (
            "run-plugin-docs",
            "hooks.rs and plugins.md disagree on two hooks. Which should the reference follow?",
        ),
        ("run-lane-audit", goal_error),
        ("run-jitter", "52 of 52 tests passed"),
        ("run-mutants", "Goal met at check 2"),
    ] {
        workspace.apply(
            &HostUpdate::Event(RunEvent::TextDelta {
                run: RunId(id.into()),
                parent: None,
                delta: reply.into(),
            }),
            1,
        );
    }
    workspace.navigate(Route::Run(RunId("run-1".into())));
    RuneShellState::from_workspace(workspace, default_window_size().0)
}

fn sample_run(
    id: &str,
    title: &str,
    tokens: u64,
    status: RunStatus,
) -> RunView {
    let mut run = RunView::new(RunId(id.into()), title, "heiko", "gpt-6.2-sol")
        .in_repo("heiko-agent");
    run.status = status;
    run.context.used = tokens;
    run.context.window = Some(1_000_000);
    run
}

fn tool(id: &str, name: &str, subject: &str, receipt: &str) -> Item {
    let mut card = ToolCard::new(id, name, serde_json::Value::Null);
    card.summary = subject.to_owned();
    card.state = ToolState::Done {
        summary: Some(receipt.to_owned()),
    };
    Item::Tool(Box::new(card))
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
            }),
            ("new_run", |s| {
                s.apply(ShellAction::Navigate(ShellRoute::NewRun));
            }),
            ("run", |s| {
                s.apply(ShellAction::Navigate(ShellRoute::Run(
                    "run-1".to_owned(),
                )));
            }),
            ("phone", |s| {
                s.apply(ShellAction::Resize(390.0));
                s.apply(ShellAction::Navigate(ShellRoute::Inbox));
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
