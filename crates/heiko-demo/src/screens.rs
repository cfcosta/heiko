//! The demo's screens by name, for `--open` and Rune screen tests: each one
//! opens the headless workspace on a named route in the state it names.

use std::sync::Arc;

use heiko_agent::{event::RunEvent, tool::RunId};
use heiko_ui_plugin::{PluginValue, UiEvent};
use heiko_ui_state::{
    pairing::PairStep,
    route::{IssuesView, Route},
    setup::SetupStep,
    update::HostUpdate,
    workspace::headless::HeadlessWorkspace,
};
use serde_json::json;

use crate::*;

/// Opens a screen of the demo on the headless workspace, with what it needs
/// from the demo's host.
pub type Screen = fn(&mut HeadlessWorkspace, &DemoHost);

const MEMORY_STEP: &str = "import";

/// Every named screen `--open` and `t.screen` support.
pub static SCREENS: &[(&str, Screen)] = &[
    // Inbox variants
    ("inbox", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: None,
        });
    }),
    ("inbox-ask", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: Some("ask:plugin-docs".into()),
        });
    }),
    ("inbox-stopped", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: Some("stopped:lane-audit".into()),
        });
    }),
    ("inbox-land", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: Some("land:rotation-jitter".into()),
        });
    }),
    ("inbox-move", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: None,
        });
    }),
    ("inbox-pr", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: Some("pr-merge:mutants-triage".into()),
        });
    }),
    ("inbox-issues", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: Some("issues".into()),
        });
    }),
    ("inbox-rule", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: None,
        });
    }),
    ("inbox-server", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: None,
        });
    }),
    ("inbox-done", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: true,
            item: None,
        });
    }),
    // Phone top-level tabs & runs
    ("runs", |ws, _| {
        let _ = ws.navigate(Route::Runs);
    }),
    ("more", |ws, _| {
        let _ = ws.navigate(Route::More);
    }),
    ("run", |ws, _| {
        ensure_retry_after(ws);
        let _ = ws.navigate(Route::Run(run_id()));
    }),
    ("crew", |ws, _| {
        ensure_retry_after(ws);
        let _ = ws.navigate(Route::Run(run_id()));
    }),
    ("repositories", |ws, _| {
        ws.project = Some("heiko-agent".into());
        let _ = ws.navigate(Route::Repositories);
    }),
    ("repository-open", |ws, _| {
        ws.project = Some("heiko-agent".into());
        let _ = ws.navigate(Route::Repositories);
    }),
    ("land", |ws, _| {
        let run = fork_id();
        let _ = ws.navigate(Route::Run(run.clone()));
        let preview = Ok(landing_preview(true));
        let _ = ws.apply(&HostUpdate::LandingPreview { run, preview }, 0);
    }),
    ("land-repositories", |ws, _| {
        let _ = ws.navigate(Route::Run(RunId(Arc::from("rotation-jitter"))));
    }),
    ("history", |ws, _| {
        let _ = ws.navigate(Route::History);
    }),
    ("plugins", |ws, _| {
        let _ = ws.navigate(Route::Plugins);
    }),
    ("plugins-memory", |ws, _| {
        luau_entry(ws, heiko_luau_plugins::names::MEMORY);
    }),
    ("plugins-compaction", |ws, _| {
        luau_entry(ws, heiko_luau_plugins::names::COMPACTION);
    }),
    ("models", |ws, _| {
        let _ = ws.navigate(Route::Models);
    }),
    ("plan", |ws, _| {
        ensure_retry_after(ws);
        let _ = ws.navigate(Route::Plan(run_id()));
    }),
    ("compare", |ws, _| {
        ensure_retry_after(ws);
        let _ = ws.navigate(Route::Compare {
            main: run_id(),
            fork: fork_id(),
        });
    }),
    ("new", |ws, _| {
        let _ = ws.navigate(Route::NewRun);
    }),
    ("new-run", |ws, _| {
        let _ = ws.navigate(Route::NewRun);
    }),
    // Memory & Constitution & Suggestions & MCP & Skills
    ("memory", |ws, _| {
        memory_at(ws, Some("heiko-agent"), "notes");
    }),
    ("memory-you", |ws, _| {
        memory_at(ws, None, "notes");
    }),
    ("memory-note", |ws, _| {
        let link = heiko_luau_plugins::ui::project_page_link(
            heiko_luau_plugins::names::MEMORY,
            "notes",
            "heiko-agent",
        )
        .param("note", "rotation-must-drain-lanes-first");
        let _ = ws.navigate(Route::Plugin {
            plugin: heiko_luau_plugins::NAME.into(),
            page: link.page,
            params: link.params,
        });
    }),
    ("memory-import-setup", |ws, _| {
        let step = SetupStep::Plugin {
            plugin: heiko_luau_plugins::NAME,
            step: MEMORY_STEP,
        };
        setup_at(ws, step);
    }),
    ("memory-import-review", |ws, _| {
        memory_at(ws, None, "import");
    }),
    ("memory-import-banner", |ws, _| {
        memory_at(ws, Some("docbert"), "notes");
    }),
    ("constitution", |ws, _| {
        let link = heiko_luau_plugins::ui::project_page_link(
            heiko_luau_plugins::names::CONSTITUTION,
            "rules",
            "heiko-agent",
        );
        let _ = ws.navigate(Route::Plugin {
            plugin: heiko_luau_plugins::NAME.into(),
            page: link.page,
            params: link.params,
        });
    }),
    ("suggestions", |ws, _| {
        let link = heiko_luau_plugins::ui::project_page_link(
            heiko_luau_plugins::names::SUGGESTIONS,
            "suggested",
            "heiko-agent",
        );
        let _ = ws.navigate(Route::Plugin {
            plugin: heiko_luau_plugins::NAME.into(),
            page: link.page,
            params: link.params,
        });
    }),
    ("mcp", |ws, _| {
        plugin_page(ws, heiko_mcp_host::NAME, "servers", "project");
    }),
    ("mcp-add", |ws, _| {
        plugin_page(ws, heiko_mcp_host::NAME, "servers", "project");
        ws.synced.ui_state.apply(&UiEvent {
            plugin: heiko_mcp_host::NAME.to_owned(),
            key: heiko_mcp::ui::page::EDITOR.to_owned(),
            value: Some(json!({ "editing": null, "problem": null })),
        });
    }),
    ("skills", |ws, _| {
        let link = heiko_luau_plugins::ui::entry_link(
            heiko_luau_plugins::names::SKILLS,
        );
        let _ = ws.navigate(Route::Plugin {
            plugin: heiko_luau_plugins::NAME.into(),
            page: link.page,
            params: link.params,
        });
    }),
    ("ledger", |ws, _| {
        let _ = ws.navigate(Route::Plugin {
            plugin: heiko_luau_plugins::NAME.into(),
            page: heiko_luau_plugins::ui::PAGE.into(),
            params: [(
                heiko_ui_plugin::ENTRY.to_owned(),
                heiko_luau_plugins::names::FAST_COMPACTION.to_owned(),
            )]
            .into(),
        });
    }),
    // User plugins & Agents
    ("plugins-yours", |ws, host| {
        yours(ws, host, None);
    }),
    ("plugins-yours-entry", |ws, host| {
        yours(ws, host, Some("no-force-push"));
    }),
    ("agents", |ws, host| {
        agents(ws, host, AgentsAt::Overview);
    }),
    ("agent", |ws, host| {
        agents(ws, host, AgentsAt::Conversation);
    }),
    ("agent-new", |ws, host| {
        agents(ws, host, AgentsAt::New);
    }),
    ("agents-home", |ws, host| {
        agents(ws, host, AgentsAt::Home);
    }),
    // Background commands & Ask & PR
    ("background-commands", |ws, _| {
        ensure_retry_after(ws);
        let run = run_id();
        let shown = ws
            .synced
            .runs
            .iter()
            .find(|v| v.id == run)
            .is_some_and(|view| {
                view.items.iter().any(|item| {
                    matches!(item, heiko_ui_state::view::Item::Tool(card)
                        if card.call_id == "bg1")
                })
            });
        if !shown {
            for (_, update) in background_script() {
                if let Some(view) =
                    ws.synced.runs.iter_mut().find(|v| v.id == run)
                {
                    view.update(update);
                }
            }
            for ended in background_ends() {
                let _ = ws.apply(
                    &HostUpdate::CallEnded {
                        run: run.clone(),
                        ended,
                        text: None,
                        turn: false,
                    },
                    0,
                );
            }
        }
        let _ = ws.navigate(Route::Run(run));
    }),
    ("ask", |ws, _| ask_at(ws, "ask")),
    ("ask-note", |ws, _| ask_at(ws, "ask-note")),
    ("ask-review", |ws, _| ask_at(ws, "ask-review")),
    ("goal", |ws, _| goal_at(ws, "working")),
    ("goal-met", |ws, _| goal_at(ws, "met")),
    ("goal-stopped", |ws, _| goal_at(ws, "stopped")),
    ("pr", |ws, _| {
        ensure_retry_after(ws);
        let run = run_id();
        let _ = ws.apply(
            &HostUpdate::PullRequest {
                run: run.clone(),
                pr: Box::new(pull_request()),
            },
            0,
        );
        let _ = ws.navigate(Route::PullRequest(run));
    }),
    ("pr-opened", |ws, _| {
        ensure_retry_after(ws);
        let run = run_id();
        let _ = ws.apply(
            &HostUpdate::PullRequest {
                run: run.clone(),
                pr: Box::new(opened_pull_request()),
            },
            0,
        );
        let _ = ws.navigate(Route::PullRequest(run));
    }),
    // Issues
    ("issues", |ws, _| {
        let _ = ws.navigate(Route::Issues {
            view: IssuesView::Board,
            column: None,
            filters: Default::default(),
        });
    }),
    ("issues-board", |ws, _| {
        let _ = ws.navigate(Route::Issues {
            view: IssuesView::Board,
            column: None,
            filters: Default::default(),
        });
    }),
    ("issues-list", |ws, _| {
        let _ = ws.navigate(Route::Issues {
            view: IssuesView::List,
            column: None,
            filters: Default::default(),
        });
    }),
    ("issue", |ws, _| {
        let _ = ws.navigate(Route::issue("is-3f2a"));
    }),
    // Onboarding steps
    ("welcome", |ws, _| setup_at(ws, SetupStep::Welcome)),
    ("setup", |ws, _| setup_at(ws, SetupStep::Welcome)),
    ("github", |ws, host| {
        let waiting = github::State::of(github::SignIn::Waiting);
        github_step(ws, host, waiting);
    }),
    ("token", |ws, host| {
        let token = github::State {
            sign_in: github::SignIn::SignedOut,
            token_form: true,
        };
        github_step(ws, host, token);
    }),
    ("github-signed-in", |ws, host| {
        github_step(ws, host, signed_in());
    }),
    ("model", |ws, host| {
        chatgpt_at(ws, host, heiko_chatgpt::ui::SignIn::None);
    }),
    ("plan-signing-in", |ws, host| {
        let url = DEMO_AUTHORIZE_URL.into();
        chatgpt_at(ws, host, heiko_chatgpt::ui::SignIn::Waiting { url });
    }),
    ("model-signed-in", |ws, host| {
        chatgpt_at(ws, host, connected());
    }),
    ("plan-declined", |ws, host| {
        let account = chatgpt_accounts()[0].label.clone();
        chatgpt_at(ws, host, heiko_chatgpt::ui::SignIn::PlanDisabled { account });
    }),
    ("not-eligible", |ws, host| {
        let account = chatgpt_accounts()[0].label.clone();
        let detail = "403 subscription_sharing_user_not_eligible · request req_7f3a9c01".into();
        chatgpt_at(
            ws,
            host,
            heiko_chatgpt::ui::SignIn::NotEligible { account, detail },
        );
    }),
    ("repos", |ws, _| setup_at(ws, SetupStep::Repos)),
    ("ready", |ws, _| setup_at(ws, SetupStep::Ready)),
    ("new-project", |ws, _| {
        ws.setup = setup(SetupStep::Repos);
        let _ = ws.new_project(&[]);
    }),
    // Pairing & Phones
    ("pair", |ws, _| pair_at(ws, PairStep::Welcome)),
    ("pair-scan", |ws, _| pair_at(ws, PairStep::Scan)),
    ("pair-address", |ws, _| pair_at(ws, PairStep::Address)),
    ("pair-paired", |ws, _| pair_at(ws, PairStep::Paired)),
    ("pair-unreachable", |ws, _| pair_at(ws, PairStep::Unreachable)),
    ("phones", |ws, host| {
        let data = PluginValue::typed(phones());
        ws.synced
            .catalog
            .plugin_data
            .insert(heiko_phones::NAME.into(), data.clone());
        if let Some(info) = ws
            .synced
            .catalog
            .plugins
            .iter()
            .find(|p| p.name == heiko_phones::NAME)
            .cloned()
        {
            host.pin(info, data);
        }
        let _ = ws.navigate(Route::Plugin {
            plugin: heiko_phones::NAME.into(),
            page: heiko_phones::PAGE.into(),
            params: Default::default(),
        });
    }),
];

fn ensure_retry_after(ws: &mut HeadlessWorkspace) {
    let id = run_id();
    if !ws.synced.runs.iter().any(|r| r.id == id) {
        let _ = ws.apply(&HostUpdate::Run(Box::new(retry_after())), 0);
    }
}

fn ask_at(ws: &mut HeadlessWorkspace, screen: &str) {
    ensure_retry_after(ws);
    let run = run_id();
    let fixture = match screen {
        "ask-note" => "note",
        "ask-review" => "review",
        _ => "ask",
    };
    let state = luau_fixture(heiko_luau_plugins::names::ASK, fixture);
    let call = &state["state"]["calls"][0];
    let call_id = call["call"].as_str().unwrap_or_default();
    let already = ws
        .synced
        .runs
        .iter()
        .find(|r| r.id == run)
        .is_some_and(|view| {
            view.items.iter().any(|item| {
                matches!(item, heiko_ui_state::view::Item::Tool(card)
                    if card.call_id == call_id)
            })
        });
    if !already {
        let _ = ws.apply(
            &HostUpdate::Event(RunEvent::ToolStart {
                run: run.clone(),
                call_id: call_id.into(),
                tool: "ask".into(),
                args: call["ask"].clone(),
                parent: None,
            }),
            0,
        );
    }
    for body in luau(heiko_luau_plugins::names::ASK, fixture) {
        let _ = ws.apply(
            &HostUpdate::PluginFold {
                run: run.clone(),
                plugin: heiko_luau_plugins::NAME.into(),
                body,
            },
            0,
        );
    }
    let _ = ws.navigate(Route::Run(run));
}

fn goal_at(ws: &mut HeadlessWorkspace, fixture: &str) {
    ensure_retry_after(ws);
    let run = run_id();
    for body in luau(heiko_luau_plugins::names::GOAL, fixture) {
        let _ = ws.apply(
            &HostUpdate::PluginFold {
                run: run.clone(),
                plugin: heiko_luau_plugins::NAME.into(),
                body,
            },
            0,
        );
    }
    let _ = ws.navigate(Route::Run(run));
}

fn setup_at(ws: &mut HeadlessWorkspace, step: SetupStep) {
    ws.setup = setup(step);
    if step == SetupStep::Ready {
        ws.set_project_name("heiko");
    }
    let _ = ws.navigate(Route::Setup(step));
}

fn chatgpt_at(
    ws: &mut HeadlessWorkspace,
    host: &DemoHost,
    sign_in: heiko_chatgpt::ui::SignIn,
) {
    let data = PluginValue::typed(chatgpt(sign_in));
    ws.synced
        .catalog
        .plugin_data
        .insert(heiko_chatgpt::NAME.into(), data.clone());
    if let Some(info) = ws
        .synced
        .catalog
        .plugins
        .iter()
        .find(|p| p.name == heiko_chatgpt::NAME)
        .cloned()
    {
        host.pin(info, data);
    }
    setup_at(ws, CHATGPT_STEP);
}

fn github_step(ws: &mut HeadlessWorkspace, host: &DemoHost, state: github::State) {
    let _ = host.set_github(state);
    let catalog = host.catalog(ws.synced.catalog.clone());
    let _ = ws.apply(&HostUpdate::Catalog(Box::new(catalog)), 0);
    setup_at(ws, GITHUB_STEP);
}

fn pair_at(ws: &mut HeadlessWorkspace, step: PairStep) {
    ws.pairing = pairing(step);
    let _ = ws.navigate(Route::Pair(step));
}

fn memory_at(ws: &mut HeadlessWorkspace, project: Option<&str>, page: &str) {
    let link = match project {
        Some(project) => heiko_luau_plugins::ui::project_page_link(
            heiko_luau_plugins::names::MEMORY,
            page,
            project,
        ),
        None => heiko_luau_plugins::ui::app_page_link(
            heiko_luau_plugins::names::MEMORY,
            page,
        ),
    };
    let _ = ws.navigate(Route::Plugin {
        plugin: heiko_luau_plugins::NAME.into(),
        page: link.page,
        params: link.params,
    });
}

fn luau_entry(ws: &mut HeadlessWorkspace, entry: &str) {
    let link = heiko_luau_plugins::ui::entry_link(entry);
    let _ = ws.navigate(Route::Plugin {
        plugin: heiko_luau_plugins::NAME.into(),
        page: link.page,
        params: link.params,
    });
}

fn plugin_page(
    ws: &mut HeadlessWorkspace,
    plugin: &str,
    page: &str,
    scope: &str,
) {
    let mut params = std::collections::BTreeMap::new();
    params.insert(heiko_ui_plugin::SCOPE.to_owned(), scope.to_owned());
    if let Some(proj) = ws.project.clone() {
        params.insert("project".to_owned(), proj.0);
    }
    let _ = ws.navigate(Route::Plugin {
        plugin: plugin.to_owned(),
        page: page.to_owned(),
        params,
    });
}

fn yours(ws: &mut HeadlessWorkspace, host: &DemoHost, entry: Option<&str>) {
    use heiko_luau_plugins::{
        Declaration,
        Entry,
        Hooks,
        Overview,
        Standing,
        TestResult,
        Uses,
    };

    let test = |file: &str, name: &str, error: Option<&str>| TestResult {
        file: file.into(),
        name: name.into(),
        passed: error.is_none(),
        error: error.map(Into::into),
        ..Default::default()
    };
    let entry_fn = |name: &str,
                    description: &str,
                    standing: Standing,
                    tests: Vec<TestResult>| Entry {
        name: name.into(),
        description: description.into(),
        version: "0.1.0".into(),
        keeps_earlier: !matches!(standing, Standing::Active),
        standing,
        declaration: Some(Declaration {
            name: name.into(),
            description: description.into(),
            uses: Uses::default(),
            settings: None,
            hooks: Hooks::default(),
            ..Default::default()
        }),
        tests,
        built_in: false,
        overrides_built_in: false,
        app: None,
    };
    let overview = Overview {
        projects: Vec::new(),
        own_project: None,
        commit: Some("4f2a9c1".into()),
        error: None,
        plugins: vec![
            entry_fn(
                "commit-style",
                "Checks commit messages match conventional commits.",
                Standing::Active,
                vec![test("style", "accepts feat(ui)", None)],
            ),
            entry_fn(
                "no-force-push",
                "Blocks git push --force on protected branches.",
                Standing::Active,
                vec![
                    test("push", "allows normal push", None),
                    test("push", "blocks --force", None),
                    test("push", "blocks -f", None),
                    test("push", "allows --force-with-lease", None),
                    test("push", "blocks main rewrite", None),
                ],
            ),
        ],
    };
    let data = PluginValue::typed(overview);
    ws.synced
        .catalog
        .plugin_data
        .insert(heiko_luau_plugins::NAME.into(), data.clone());
    if let Some(info) = ws
        .synced
        .catalog
        .plugins
        .iter()
        .find(|p| p.name == heiko_luau_plugins::NAME)
        .cloned()
    {
        host.pin(info, data);
    }
    let mut params = std::collections::BTreeMap::new();
    if let Some(name) = entry {
        params.insert(heiko_ui_plugin::ENTRY.to_owned(), name.to_owned());
    }
    let _ = ws.navigate(Route::Plugin {
        plugin: heiko_luau_plugins::NAME.into(),
        page: heiko_luau_plugins::ui::PAGE.into(),
        params,
    });
}

enum AgentsAt {
    Overview,
    Conversation,
    New,
    Home,
}

fn agents(ws: &mut HeadlessWorkspace, host: &DemoHost, at: AgentsAt) {
    use heiko_agents::{
        Agent,
        Overview,
        Status,
        Trigger,
        TriggerKind,
        event::{Batch, Event, Kind},
    };
    use heiko_ai::message::{
        AssistantBlock,
        AssistantMessage,
        Message,
        StopReason,
        TextContent,
        Usage,
        UserContent,
        UserMessage,
    };

    let now = heiko_agents::shown::now();
    let main = |name: &str| RunId(format!("agent-{name}").into());
    let pr_triage = Agent {
        name: "pr-triage".into(),
        purpose: "Triages incoming pull requests and summarizes diffs.".into(),
        status: Status::Working,
        triggers: vec![Trigger {
            name: "pulls".into(),
            kind: TriggerKind::Poll {
                source: "mcp__github__list_pull_requests".into(),
                every: "5m".into(),
                tool: Some("mcp__github__list_pull_requests".into()),
                args: None,
                http: None,
            },
            last: Some(now - 240),
            next: Some(now + 60),
            error: None,
            live: None,
        }],
        versions: Vec::new(),
        used_today: 42_000,
        cap_today: 1_000_000,
        queued: 0,
        last: None,
        model: heiko_agents::default_model(),
        effort: heiko_agents::DEFAULT_EFFORT.into(),
        chat: Some(main("pr-triage").0.to_string()),
        secrets: Vec::new(),
        sandbox: None,
        notices: Vec::new(),
        scheduled: Vec::new(),
    };
    let overview = Overview {
        agents: vec![pr_triage],
        models: vec![
            "gpt-6.2-sol".into(),
            "gpt-6.1-mini".into(),
            "gpt-5.4".into(),
            "gpt-5.4-mini".into(),
        ],
        ..Overview::default()
    };
    let data = PluginValue::typed(overview);
    ws.synced
        .catalog
        .plugin_data
        .insert(heiko_agents::NAME.into(), data.clone());
    if let Some(info) = ws
        .synced
        .catalog
        .plugins
        .iter()
        .find(|p| p.name == heiko_agents::NAME)
        .cloned()
    {
        host.pin(info, data);
    }

    let batch = Batch {
        events: vec![Event {
            trigger: "pulls".into(),
            kind: Kind::Poll,
            id: "pulls:412".into(),
            at: now - 75,
            data: json!({
                "number": 412,
                "title": "Fold the plugins tree on narrow windows",
                "author": "cfcosta",
            }),
        }],
    };
    let messages = [
        Message::User(UserMessage {
            content: UserContent::Text(
                "Watch new pull requests on heiko-agent and label them.".into(),
            ),
            timestamp: 0,
        }),
        Message::User(UserMessage {
            content: UserContent::Text(batch.message(0)),
            timestamp: 0,
        }),
        Message::Assistant(AssistantMessage {
            content: vec![AssistantBlock::Text(TextContent {
                text: "#412 is small and UI only: labelled area/ui.".into(),
                text_signature: None,
            })],
            model: heiko_agents::default_model(),
            response_id: None,
            usage: Usage::default(),
            stop_reason: StopReason::Stop,
            error_message: None,
            timestamp: 0,
        }),
    ];
    let mut conversation = heiko_ui_state::view::RunView::from_messages(
        main("pr-triage"),
        "pr-triage",
        "coder",
        heiko_agents::default_model(),
        &messages,
    )
    .in_repo("pr-triage");
    conversation.status = heiko_ui_state::view::RunStatus::Running;
    let _ = ws.apply(&HostUpdate::Run(Box::new(conversation)), 0);

    let agent_page = |page: &str| Route::Plugin {
        plugin: heiko_agents::NAME.to_owned(),
        page: page.to_owned(),
        params: Default::default(),
    };
    match at {
        AgentsAt::Overview => {
            let _ = ws.navigate(agent_page(heiko_agents::ui::OVERVIEW));
        }
        AgentsAt::Conversation => {
            let _ = ws.navigate(Route::Run(main("pr-triage")));
        }
        AgentsAt::New => {
            let _ = ws.navigate(agent_page(heiko_agents::ui::NEW));
        }
        AgentsAt::Home => {
            let _ = ws.navigate(Route::Inbox {
                done: false,
                item: None,
            });
        }
    }
}

/// Opens the named screen on `ws`, returning `false` if no screen has that name.
pub fn open(name: &str, ws: &mut HeadlessWorkspace, host: &DemoHost) -> bool {
    if let Some((_, screen)) = SCREENS.iter().find(|(n, _)| *n == name) {
        screen(ws, host);
        return true;
    }
    if let Some(rest) = name.strip_prefix("page:") {
        let (path, query_str) = rest.split_once('?').unwrap_or((rest, ""));
        if let Some((plugin, page)) = path.split_once('/') {
            let query = query_str
                .split('&')
                .filter(|pair| !pair.is_empty())
                .map(|pair| match pair.split_once('=') {
                    Some((k, v)) => (k.to_owned(), v.to_owned()),
                    None => (pair.to_owned(), String::new()),
                })
                .collect();
            let _ = ws.navigate(Route::Plugin {
                plugin: plugin.to_owned(),
                page: page.to_owned(),
                params: query,
            });
            return true;
        }
    }
    false
}
