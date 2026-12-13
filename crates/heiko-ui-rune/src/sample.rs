//! The local catalog and history used by the Rune example and previews.

use heiko_agent::{
    event::{RunEvent, StopReason},
    tool::RunId,
};
use heiko_crdt::dot::ReplicaId;
use heiko_ui_data::theme::Accent;
use heiko_ui_plugin::{PluginInfo, ProjectId};
use heiko_ui_state::{
    catalog::{Catalog, Project, Repo},
    models::{ModelOption, Models},
    update::HostUpdate,
    view::{ContextWindow, Item, RunStatus, RunView, ToolCard, ToolState},
    workspace::headless::HeadlessWorkspace,
};

pub(crate) fn workspace() -> HeadlessWorkspace {
    let mut workspace = HeadlessWorkspace::new(ReplicaId::random());
    workspace.apply(&HostUpdate::Catalog(Box::new(catalog())), 0);
    workspace.apply(&HostUpdate::History(history()), 0);
    workspace.select_project(&ProjectId("heiko".into()));
    for (id, revision, reply) in [
        (
            "run-1",
            1,
            "Desktop, narrow, and phone layouts now share one state reducer and zero-overflow layout rules.",
        ),
        ("run-2", 2, "Confirm reset timezone policy."),
    ] {
        workspace.apply(
            &HostUpdate::Event(RunEvent::TextDelta {
                run: RunId(id.into()),
                parent: None,
                delta: reply.into(),
            }),
            revision,
        );
    }
    workspace
}

fn catalog() -> Catalog {
    let heiko = Repo {
        trunk: Some("rune-shell".into()),
        open_prs: 4,
        ..Repo::new("heiko", "/sample/heiko")
    };
    let plugins =
        Repo::new("heiko-plugins", "/sample/heiko-plugins").in_project("heiko");
    let docs = Repo {
        trunk: Some("main".into()),
        ..Repo::new("docs", "/sample/docs")
    };
    Catalog {
        agent: "heiko".into(),
        person: "you".into(),
        projects: vec![
            Project::new(
                "heiko",
                "heiko",
                [heiko.id.clone(), plugins.id.clone()],
            ),
            Project::new("docs", "docs", [docs.id.clone()]),
        ],
        repos: vec![heiko, plugins, docs],
        open_projects: vec![ProjectId("heiko".into())],
        models: Models {
            options: [
                ("claude-sonnet-4", "Claude Sonnet 4", "Anthropic", 200_000),
                ("gpt-5.4", "GPT-5.4", "OpenAI", 256_000),
                ("gemini-2.5-pro", "Gemini 2.5 Pro", "Google", 1_000_000),
            ]
            .into_iter()
            .map(|(id, name, provider, context)| ModelOption {
                id: id.into(),
                name: Some(name.into()),
                provider: provider.into(),
                provider_label: provider.into(),
                context,
                reasoning: false,
                efforts: Vec::new(),
                speeds: Vec::new(),
                tier: None,
            })
            .collect(),
            ..Models::default()
        },
        plugins: [
            (
                "checks",
                "Runs repository test and lint checks after edits",
                Accent::Teal,
            ),
            (
                "memory",
                "Recalls project notes across runs",
                Accent::Purple,
            ),
            (
                "search",
                "Indexes repository symbols and files",
                Accent::Cyan,
            ),
        ]
        .into_iter()
        .map(|(name, description, accent)| PluginInfo {
            name: name.into(),
            description: description.into(),
            accent: Some(accent),
            ..PluginInfo::default()
        })
        .collect(),
        ..Catalog::default()
    }
}

fn history() -> Vec<RunView> {
    let mut layout = RunView::new(
        RunId("run-1".into()),
        "Responsive Rune shell layout",
        "heiko",
        "claude-sonnet-4",
    )
    .in_repo("heiko")
    .started("Today 09:30");
    layout.status = RunStatus::Running;
    layout.context = ContextWindow {
        used: 184_200,
        window: Some(1_000_000),
        before: None,
    };
    layout.items = vec![
        Item::User("Build the responsive shell across desktop, narrow, and phone sizes.".into()),
        tool("s-1", "read", "crates/heiko-ui-data/src/theme.rs", Some("1,343 lines")),
        tool("s-2", "write", "crates/heiko-ui-rune/src/shell.rs", Some("+240 -0")),
        tool("s-3", "exec", "cargo nextest run --release -p heiko-ui-rune", None),
    ];

    let mut audit = RunView::new(
        RunId("run-2".into()),
        "Audit token budget counters",
        "heiko",
        "gpt-5.4",
    )
    .in_repo("heiko")
    .started("Today 09:00");
    audit.status = RunStatus::Running;
    audit.context.used = 62_400;
    audit.items = vec![Item::User(
        "Verify daily token caps reset at midnight UTC.".into(),
    )];

    let mut docs = RunView::new(
        RunId("run-3".into()),
        "Refresh keyboard shortcut guide",
        "heiko",
        "gemini-2.5-pro",
    )
    .in_repo("docs")
    .started("Yesterday 16:00");
    docs.status = RunStatus::Finished(StopReason::Stop);
    docs.context.used = 29_100;
    docs.context.window = Some(500_000);
    docs.items = vec![Item::Text(
        "Updated Ctrl+K search and navigation shortcuts.".into(),
    )];
    vec![layout, audit, docs]
}

fn tool(id: &str, name: &str, subject: &str, receipt: Option<&str>) -> Item {
    let mut card = ToolCard::new(id, name, serde_json::Value::Null);
    card.summary = subject.into();
    if let Some(receipt) = receipt {
        card.state = ToolState::Done {
            summary: Some(receipt.into()),
        };
    }
    Item::Tool(Box::new(card))
}
