//! The demo's screens by name, for `--open` and Rune screen tests: each one
//! opens the headless workspace on a named route in the state it names.

use std::{collections::BTreeMap, sync::Arc};

use heiko_agent::{event::RunEvent, tool::RunId};
use heiko_ai::message::{
    AssistantBlock,
    AssistantMessage,
    EventCard,
    EventKind,
    EventPreview,
    InputBlock,
    Message,
    StopReason as AiStop,
    TextContent,
    ToolCall,
    ToolResultMessage,
    Usage,
    UserContent,
    UserMessage,
};
use heiko_luau_plugins::names as luau_names;
use heiko_ui_plugin::{
    OwnerId,
    PluginValue,
    Scope,
    UiEvent,
    agents::{
        apps::{About, Editor, write_about},
        chat::{AppChat, ChatTurn, Edit, Message as ChatMessage, Said, Steps},
    },
};
use heiko_ui_state::{
    pairing::PairStep,
    route::{IssuesView, Route},
    setup::SetupStep,
    tabs::{TabSize, Thing},
    update::HostUpdate,
    workspace::headless::HeadlessWorkspace,
};
use serde_json::{Value, json};

use crate::*;

/// Opens a screen of the demo on the headless workspace, with what it needs
/// from the demo's host.
pub type Screen = fn(&mut HeadlessWorkspace, &DemoHost);

fn nav(ws: &mut HeadlessWorkspace, route: Route) {
    let _ = ws.navigate(route);
}

fn rid(id: &str) -> RunId {
    RunId(Arc::from(id))
}

fn user_msg(body: impl Into<String>) -> Message {
    Message::User(UserMessage::new(UserContent::Text(body.into()), 0))
}

fn assistant_msg(model: impl Into<String>, body: &str) -> Message {
    Message::Assistant(AssistantMessage {
        content: vec![AssistantBlock::Text(TextContent {
            text: body.into(),
            text_signature: None,
        })],
        model: model.into(),
        response_id: None,
        usage: Usage::default(),
        stop_reason: AiStop::Stop,
        error_message: None,
        timestamp: 0,
    })
}

/// Every named screen `--open` and `t.screen` support.
pub static SCREENS: &[(&str, Screen)] = &[
    // Home & Issues
    ("home", |ws, _| {
        let _ = ws.select_owner(docbert());
    }),
    // Phone top-level tabs & runs
    ("more", |ws, _| nav(ws, Route::More)),
    ("run", open_run),
    ("repositories", open_repositories),
    ("repository-open", open_repositories),
    // Every workspace's open runs (ADR 0080).
    ("active", |ws, _| {
        ensure_retry_after(ws);
        nav(ws, Route::Active);
    }),
    ("conversations", |ws, _| nav(ws, Route::Conversations)),
    ("plugins", |ws, _| nav(ws, Route::Plugins)),
    ("plugins-memory", |ws, _| luau_entry(ws, luau_names::MEMORY)),
    ("plugins-compaction", |ws, _| {
        luau_entry(ws, luau_names::COMPACTION)
    }),
    ("models", |ws, _| nav(ws, Route::Models)),
    // The accounts' own page, which a phone opens from its Models
    // screen; a wider window draws the Models screen for it.
    ("accounts", |ws, _| {
        nav(ws, Route::Models);
        nav(ws, Route::Accounts);
    }),
    // Memory & Constitution & Suggestions & MCP & Skills
    ("memory", |ws, _| {
        luau_page(
            ws,
            luau_names::MEMORY,
            "notes",
            heiko_ui_plugin::sample::CEO.into(),
        )
    }),
    ("memory-you", |ws, _| {
        luau_page(ws, luau_names::MEMORY, "notes", Scope::App)
    }),
    ("memory-note", |ws, _| {
        navigate_luau_link(
            ws,
            heiko_luau_plugins::ui::page_link(
                luau_names::MEMORY,
                "notes",
                heiko_ui_plugin::sample::CEO.into(),
            )
            .param("note", "0"),
        );
    }),
    ("memory-agent", |ws, _| {
        luau_page(ws, luau_names::MEMORY, "notes", docbert().into())
    }),
    ("mcp", |ws, _| {
        nav(
            ws,
            Route::Plugin {
                plugin: heiko_mcp::NAME.into(),
                page: "servers".into(),
                params: BTreeMap::new(),
            },
        )
    }),
    ("skills", |ws, _| luau_entry(ws, luau_names::SKILLS)),
    // User plugins & Agents
    ("plugins-yours", |ws, host| yours(ws, host, None)),
    ("plugins-yours-entry", |ws, host| {
        yours(ws, host, Some("no-force-push"))
    }),
    ("agents", |ws, host| agents(ws, host, AgentsAt::Overview)),
    ("agent", |ws, host| agents(ws, host, AgentsAt::Conversation)),
    ("agent-new", |ws, host| agents(ws, host, AgentsAt::New)),
    ("agents-home", |ws, host| agents(ws, host, AgentsAt::Home)),
    // An app with its chat beside it (ADR 0096).
    ("company-question", |ws, host| company(ws, host, "question")),
    ("company", |ws, host| company(ws, host, "morning")),
    ("app", |ws, host| {
        agents(ws, host, AgentsAt::App(TabSize::Both))
    }),
    ("app-alone", |ws, host| {
        agents(ws, host, AgentsAt::App(TabSize::Thing))
    }),
    ("app-chat", |ws, host| {
        agents(ws, host, AgentsAt::App(TabSize::Session))
    }),
    // One agent answers, another waits for its turn, and the app asks.
    ("app-busy", |ws, host| agents(ws, host, AgentsAt::AppBusy)),
    // Background commands & Ask & PR
    ("background-commands", |ws, _| open_background_commands(ws)),
    ("outputs", |ws, _| outputs_at(ws, "outputs")),
    ("outputs-saved", |ws, _| outputs_at(ws, "saved")),
    ("outputs-page", |ws, _| {
        luau_page(
            ws,
            luau_names::OUTPUTS,
            "outputs",
            heiko_ui_plugin::sample::CEO.into(),
        )
    }),
    ("pr", |ws, _| open_pr(ws, pull_request())),
    ("pr-opened", |ws, _| open_pr(ws, opened_pull_request())),
    // Review & ship (ADR 0082)
    ("ship-local", |ws, _| {
        ship_at(ws, Some(local_review()), AGENT_HEAD)
    }),
    ("ship-review", |ws, _| ship_at(ws, None, AGENT_HEAD)),
    ("ship-draft", |ws, _| {
        ship_at(ws, Some(pull_request()), AGENT_HEAD)
    }),
    ("ship-outdated", |ws, _| {
        ship_at(ws, Some(pull_request()), AGENT_NEXT)
    }),
    ("ship-stale", |ws, _| {
        ship_at(ws, Some(repushed_pull_request()), AGENT_NEXT)
    }),
    ("ship-ready", |ws, _| {
        ship_at(ws, Some(opened_pull_request()), AGENT_HEAD)
    }),
    ("ship-checks", |ws, _| {
        ship_at(ws, Some(opened_pull_request()), AGENT_HEAD);
        let _ = ws.set_plugin_ui(
            heiko_vcs::ui::NAME,
            format!("page:{}", run_id().0),
            Some(json!("checks")),
            0,
        );
    }),
    // Issues
    ("issues", open_issues_board),
    ("issues-board", open_issues_board),
    ("issues-proposed", |ws, host| {
        propose_move(ws, host);
        nav(ws, Route::board());
    }),
    ("issues-list", |ws, _| {
        nav(
            ws,
            Route::Issues {
                view: IssuesView::List,
                column: None,
                filters: Default::default(),
            },
        );
    }),
    ("issue", |ws, _| nav(ws, Route::issue("is-3f2a"))),
    // The first run, and adding a repository
    ("setup", |ws, host| {
        chatgpt_at(ws, host, heiko_chatgpt::ui::SignIn::None)
    }),
    ("provider-failed", |ws, host| {
        chatgpt_at(ws, host, heiko_chatgpt::ui::SignIn::None);
        let mut data = crate::model_providers(&[]);
        data.attempt = Some(heiko_ui_plugin::keys::Attempt {
            id: Some("groq".into()),
            name: "Groq".into(),
            error: Some("Groq did not accept this key.".into()),
        });
        pin_providers(ws, host, data);
    }),
    // The same page in an app that is set up.
    ("add-provider", |ws, host| {
        nav(ws, Route::Models);
        pin_providers(ws, host, crate::model_providers(&[("groq", "Groq", 3)]));
        nav(ws, Route::Connect);
    }),
    ("github", |ws, host| {
        github_step(ws, host, github::State::of(github::SignIn::Waiting))
    }),
    ("token", |ws, host| {
        github_step(
            ws,
            host,
            github::State {
                sign_in: github::SignIn::SignedOut,
                token_form: true,
            },
        )
    }),
    ("github-signed-in", |ws, host| {
        github_step(ws, host, signed_in())
    }),
    ("plan-signing-in", |ws, host| {
        chatgpt_at(
            ws,
            host,
            heiko_chatgpt::ui::SignIn::Waiting {
                url: DEMO_AUTHORIZE_URL.into(),
            },
        )
    }),
    ("model-signed-in", |ws, host| {
        chatgpt_at(ws, host, connected())
    }),
    ("plan-declined", |ws, host| {
        let account = chatgpt_accounts()[0].label.clone();
        chatgpt_at(
            ws,
            host,
            heiko_chatgpt::ui::SignIn::PlanDisabled { account },
        )
    }),
    ("not-eligible", |ws, host| {
        let account = chatgpt_accounts()[0].label.clone();
        let detail =
            "403 subscription_sharing_user_not_eligible · request req_7f3a9c01"
                .into();
        chatgpt_at(
            ws,
            host,
            heiko_chatgpt::ui::SignIn::NotEligible { account, detail },
        )
    }),
    ("repos", |ws, _| setup_at(ws, SetupStep::Repos)),
    ("ready", |ws, _| setup_at(ws, SetupStep::Cloning)),
    // Pairing & Phones
    ("pair", |ws, _| pair_at(ws, PairStep::Welcome)),
    ("pair-scan", |ws, _| pair_at(ws, PairStep::Scan)),
    ("pair-address", |ws, _| pair_at(ws, PairStep::Address)),
    ("pair-paired", |ws, _| pair_at(ws, PairStep::Paired)),
    ("pair-unreachable", |ws, _| {
        pair_at(ws, PairStep::Unreachable)
    }),
    // What waits for an unreachable computer (ADR 0081).
    ("outbox", |ws, _| {
        ensure_retry_after(ws);
        pair_at(ws, PairStep::Unreachable);
        ws.pairing
            .update(heiko_ui_state::pairing::PairingUpdate::Unsent(outbox()));
    }),
    ("phones", |ws, host| {
        pin_plugin_data(
            ws,
            host,
            heiko_phones::NAME,
            PluginValue::typed(phones()),
        );
        nav(
            ws,
            Route::Plugin {
                plugin: heiko_phones::NAME.into(),
                page: heiko_phones::PAGE.into(),
                params: Default::default(),
            },
        );
    }),
    // Additional README / board demo screens
    ("run-investigating", open_run_investigating),
    ("issue-pr", |ws, _| nav(ws, Route::issue("is-7a20"))),
    ("issue-empty", |ws, _| nav(ws, Route::issue("is-ced7"))),
    // An issue's edit form, open with no run (ADR 0079).
    ("issue-edit", |ws, _| {
        use heiko_ui_state::workspace::issue_form::Form;
        let data = luau_fixture(luau_names::ISSUES, "demo");
        let book: heiko_ui_plugin::points::IssueBook = serde_json::from_value(
            data["owner_data"][heiko_ui_plugin::sample::CEO.to_string()]["issues"].clone(),
        )
        .expect("demo issue book");
        let issue = book.issue("is-3f2a").expect("retry issue");
        nav(ws, Route::issue(issue.id.clone()));
        Form::at(ws, heiko_luau_plugins::NAME)
            .expect("issue page")
            .open(ws, issue.title.clone(), issue.description.clone());
    }),
    ("log", |ws, _| open_vcs_log(ws)),
    ("status", |ws, _| open_vcs_card(ws, STATUS_CALL, SHOW_FILE)),
    ("show", |ws, _| open_vcs_card(ws, SHOW_CALL, SHOW_FILE)),
    ("diff", |ws, _| open_vcs_card(ws, DIFF_CALL, DIFF_FILE)),
    ("commit", |ws, _| open_vcs_card(ws, COMMIT_CALL, DIFF_FILE)),
    ("push", open_run),
    ("pushed", open_run),
    ("uploads", |ws, _| open_uploads(ws)),
    ("codemode", |ws, _| open_codemode(ws)),
    ("skill", |ws, _| open_skill(ws)),
];

fn propose_move(ws: &mut HeadlessWorkspace, host: &DemoHost) {
    host.propose_move();
    let catalog = host.catalog(crate::catalog());
    let _ = ws.apply(&HostUpdate::catalog(catalog), 0);
}

fn open_run(ws: &mut HeadlessWorkspace, _: &DemoHost) {
    ensure_retry_after(ws);
    ws.synced.catalog.models.settings.composer.effort =
        heiko_ui_state::models::Effort::Exact(
            heiko_ai::responses::request::ReasoningEffort::High,
        );
    nav(ws, Route::Run(run_id()));
}

fn open_repositories(ws: &mut HeadlessWorkspace, _: &DemoHost) {
    nav(ws, Route::Repositories);
}

fn open_issues_board(ws: &mut HeadlessWorkspace, _: &DemoHost) {
    nav(ws, Route::board());
}

fn open_run_investigating(ws: &mut HeadlessWorkspace, _: &DemoHost) {
    let run = rid("last-day-audit");
    if !ws.synced.runs.iter().any(|r| r.id == run) {
        let mut view =
            RunView::new(run.clone(), "Audit the last day", "coder", MODEL)
                .in_owner(heiko_ui_plugin::sample::CEO, "heiko-agent")
                .started("today 11:58");
        view.push_user(
            "Hey, I want you to do an audit of the last 24h of changes.",
        );
        view.status = RunStatus::Running;
        let _ = ws.apply(&HostUpdate::Run(Box::new(view)), 0);
    }
    nav(ws, Route::Run(run));
}

fn open_pr(ws: &mut HeadlessWorkspace, pr: ChangeReview) {
    ship_at(ws, Some(pr), AGENT_HEAD)
}

fn pin_plugin_data(
    ws: &mut HeadlessWorkspace,
    host: &DemoHost,
    plugin: &str,
    data: PluginValue,
) {
    ws.synced
        .catalog
        .plugin_data
        .insert(plugin.into(), data.clone());
    if let Some(info) = ws
        .synced
        .catalog
        .plugins
        .iter()
        .find(|p| p.name == plugin)
        .cloned()
    {
        host.pin(info, data);
    }
}

fn pin_providers(
    ws: &mut HeadlessWorkspace,
    host: &DemoHost,
    data: heiko_ui_plugin::keys::Data,
) {
    pin_plugin_data(
        ws,
        host,
        heiko_ui_plugin::keys::NAME,
        PluginValue::typed(data),
    );
}

fn set_ui_state(
    ws: &mut HeadlessWorkspace,
    plugin: &str,
    key: String,
    value: Value,
) {
    ws.synced.ui_state.apply(&UiEvent {
        plugin: plugin.to_owned(),
        key,
        value: Some(value),
    });
}

fn apply_luau_folds(
    ws: &mut HeadlessWorkspace,
    run: &RunId,
    bodies: impl IntoIterator<Item = Value>,
) {
    for body in bodies {
        let _ = ws.apply(
            &HostUpdate::PluginRecord {
                run: run.clone(),
                plugin: heiko_luau_plugins::NAME.into(),
                body,
            },
            0,
        );
    }
}

fn run_is_empty(ws: &HeadlessWorkspace, run: &RunId) -> bool {
    ws.synced
        .runs
        .iter()
        .find(|r| &r.id == run)
        .is_some_and(|r| r.items.is_empty())
}

fn apply_tool_call(
    ws: &mut HeadlessWorkspace,
    run: &RunId,
    call_id: &str,
    tool: &str,
    args: Value,
    output: heiko_agent::tool::ToolOutput,
    is_error: bool,
) {
    let _ = ws.apply(
        &HostUpdate::Event(RunEvent::ToolStart {
            run: run.clone(),
            call_id: call_id.to_owned(),
            tool: tool.into(),
            args,
            parent: None,
        }),
        0,
    );
    let _ = ws.apply(
        &HostUpdate::Event(RunEvent::ToolEnd {
            run: run.clone(),
            call_id: call_id.to_owned(),
            output: Arc::new(output),
            is_error,
            parent: None,
        }),
        0,
    );
}

fn ship_at(ws: &mut HeadlessWorkspace, pr: Option<ChangeReview>, agent: &str) {
    ensure_retry_after(ws);
    let run = run_id();
    if let Some(view) = ws.synced.runs.iter_mut().find(|v| v.id == run) {
        if crate::run_change(view).is_none() {
            *view = retry_after();
            for (_, update) in crate::script() {
                view.update(update);
            }
        }
        view.status = RunStatus::Finished(heiko_agent::event::StopReason::Stop);
    }
    let _ = ws.apply(
        &HostUpdate::Revision {
            run: run.clone(),
            revision: Some(agent.to_owned()),
        },
        0,
    );
    if let Some(pr) = pr {
        let _ = ws.apply(
            &HostUpdate::Review {
                run: run.clone(),
                review: Box::new(pr),
            },
            0,
        );
    }
    nav(ws, Route::PullRequest(run));
}

fn ensure_retry_after(ws: &mut HeadlessWorkspace) {
    let id = run_id();
    if !ws.synced.runs.iter().any(|r| r.id == id) {
        let _ = ws.apply(&HostUpdate::Run(Box::new(retry_after())), 0);
    }
}

fn ensure_empty_seeded(
    ws: &mut HeadlessWorkspace,
    run: &RunId,
    turn: u32,
    used: u64,
    steered: Option<&str>,
) {
    if !run_is_empty(ws, run) {
        return;
    }
    if let Some(text) = steered {
        let _ = ws.apply(
            &HostUpdate::Event(RunEvent::Steered {
                source: heiko_ai::message::InputSource::Person,
                run: run.clone(),
                text: text.into(),
                request: None,
            }),
            0,
        );
    }
    seed_turn(ws, run, turn, used);
}

fn outputs_at(ws: &mut HeadlessWorkspace, fixture: &str) {
    ensure_retry_after(ws);
    let run = run_id();
    let records = luau_fixture(luau_names::OUTPUTS, fixture);
    apply_luau_folds(ws, &run, luau_records_of(luau_names::OUTPUTS, &records));
    nav(ws, Route::Run(run));
}

fn setup_at(ws: &mut HeadlessWorkspace, step: SetupStep) {
    // Whatever was open before, this one is the first setup.
    nav(ws, Route::board());
    ws.setup = setup(step);
    nav(ws, Route::Setup(step));
}

fn chatgpt_at(
    ws: &mut HeadlessWorkspace,
    host: &DemoHost,
    sign_in: heiko_chatgpt::ui::SignIn,
) {
    ws.synced.catalog.models.access.signed_in =
        matches!(sign_in, heiko_chatgpt::ui::SignIn::Connected { .. });
    pin_providers(ws, host, crate::model_providers(&[]));
    let data = if matches!(sign_in, heiko_chatgpt::ui::SignIn::None) {
        heiko_chatgpt::ui::Data {
            sign_in,
            accounts: Vec::new(),
        }
    } else {
        chatgpt(sign_in)
    };
    pin_plugin_data(ws, host, heiko_chatgpt::NAME, PluginValue::typed(data));
    setup_at(ws, SetupStep::Connect);
}

fn github_step(
    ws: &mut HeadlessWorkspace,
    host: &DemoHost,
    state: github::State,
) {
    github_sign_in(ws, host, state);
    nav(ws, Route::board());
    let _ = ws.start_setup(SetupStep::Repos);
    nav(ws, Route::Setup(GITHUB_STEP));
}

fn outbox() -> Vec<heiko_ui_state::pairing::Waiting> {
    [
        (
            41,
            "Message “Cap the hint at max_delay too”",
            Some(run_id()),
            2,
        ),
        (42, "Close the run", Some(run_id()), 0),
        (43, "Create issue “Retry jitter on 503”", None, 0),
    ]
    .into_iter()
    .map(|(id, what, run, sends)| heiko_ui_state::pairing::Waiting {
        id,
        what: what.into(),
        run,
        sends,
    })
    .collect()
}

fn pair_at(ws: &mut HeadlessWorkspace, step: PairStep) {
    ws.pairing = pairing(step);
    nav(ws, Route::Pair(step));
}

fn navigate_luau_link(ws: &mut HeadlessWorkspace, link: heiko_ui_plugin::Link) {
    nav(
        ws,
        Route::Plugin {
            plugin: heiko_luau_plugins::NAME.into(),
            page: link.page,
            params: link.params,
        },
    );
}

fn luau_page(
    ws: &mut HeadlessWorkspace,
    plugin: &str,
    page: &str,
    scope: Scope,
) {
    navigate_luau_link(
        ws,
        heiko_luau_plugins::ui::page_link(plugin, page, scope),
    );
}

fn luau_entry(ws: &mut HeadlessWorkspace, entry: &str) {
    navigate_luau_link(ws, heiko_luau_plugins::ui::entry_link(entry));
}

fn yours(ws: &mut HeadlessWorkspace, host: &DemoHost, entry: Option<&str>) {
    use heiko_luau_plugins::{
        Declaration,
        Entry,
        EntryState,
        Hooks,
        Overview,
        PluginOrigin,
        TestResult,
        Uses,
    };

    let make_entry = |name: &str, desc: &str, tests: &[(&str, &str)]| Entry {
        name: name.into(),
        description: desc.into(),
        version: "0.1.0".into(),
        state: EntryState::Active {
            declaration: std::sync::Arc::new(Declaration {
                name: name.into(),
                description: desc.into(),
                uses: Uses::default(),
                settings: None,
                hooks: Hooks::default(),
                ..Default::default()
            }),
            app: None,
            origin: PluginOrigin::User {},
        },
        tests: tests
            .iter()
            .map(|&(file, test_name)| TestResult {
                file: file.into(),
                name: test_name.into(),
                passed: true,
                error: None,
                ..Default::default()
            })
            .collect(),
    };
    // Only the user's entries change. Keep the built-ins backing other
    // screens when navigating away from the plugin directory.
    let mut overview = ws.synced.catalog.plugin_data[heiko_luau_plugins::NAME]
        .get::<Overview>()
        .clone();
    overview.commit = Some("4f2a9c1".into());
    overview
        .plugins
        .retain(|e| e.source() != heiko_luau_plugins::PackageSource::User);
    overview.plugins.extend([
        make_entry(
            "commit-style",
            "Checks commit messages match conventional commits.",
            &[("style", "accepts feat(ui)")],
        ),
        make_entry(
            "no-force-push",
            "Blocks git push --force on protected branches.",
            &[
                ("push", "allows normal push"),
                ("push", "blocks --force"),
                ("push", "blocks -f"),
                ("push", "allows --force-with-lease"),
                ("push", "blocks main rewrite"),
            ],
        ),
    ]);
    pin_plugin_data(
        ws,
        host,
        heiko_luau_plugins::NAME,
        PluginValue::typed(overview),
    );
    let mut params = BTreeMap::new();
    if let Some(name) = entry {
        params.insert(heiko_ui_plugin::ENTRY.to_owned(), name.to_owned());
    }
    nav(
        ws,
        Route::Plugin {
            plugin: heiko_luau_plugins::NAME.into(),
            page: heiko_luau_plugins::ui::PAGE.into(),
            params,
        },
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AgentsAt {
    Overview,
    Conversation,
    New,
    Home,
    App(TabSize),
    AppBusy,
}

impl AgentsAt {
    /// How much of the app's tab shows.
    fn app(&self) -> Option<TabSize> {
        match self {
            Self::App(size) => Some(*size),
            Self::AppBusy => Some(TabSize::Both),
            _ => None,
        }
    }
}

fn homelab() -> OwnerId {
    "agent-0199b283-f06a-722b-8c75-476700ee1002"
        .parse()
        .unwrap()
}

fn docbert() -> OwnerId {
    "agent-0199b283-f06a-722b-8c75-476700ee1001"
        .parse()
        .unwrap()
}

/// An agent of the demo that waits for work.
fn waiting(
    id: OwnerId,
    name: &str,
    purpose: &str,
    used_today: u64,
) -> heiko_agents::Agent {
    heiko_agents::Agent {
        id: id.agent().expect("a demo agent"),
        name: name.into(),
        purpose: purpose.into(),
        status: heiko_agents::Status::Waiting,
        triggers: Vec::new(),
        used_today,
        grant: heiko_agents::DailyGrant {
            since: 0,
            tokens: 0,
        },
        queued: 0,
        last: None,
        settings: heiko_agents::Settings {
            model: Some(heiko_agents::default_model()),
            ..heiko_agents::Settings::default()
        },
        chat: None,
        secrets: Default::default(),
        sandbox: None,
        notices: Vec::new(),
        scheduled: Vec::new(),
    }
}

/// The agents of the demo that wait for work.
pub(crate) fn team() -> heiko_agents::Overview {
    heiko_agents::Overview {
        agents: vec![
            waiting(
                heiko_ui_plugin::sample::CEO,
                "ceo",
                "Runs the team: takes your requests and hands out the work.",
                26_000,
            ),
            waiting(
                docbert(),
                "docbert",
                "Keeps repository docs and architecture notes in sync.",
                18_000,
            ),
            waiting(
                homelab(),
                "homelab",
                "Watches NixOS hosts and flags failing services.",
                9_500,
            ),
        ],
        models: ["gpt-6.2-sol", "gpt-6.1-mini", "gpt-5.4", "gpt-5.4-mini"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        handoffs: vec![
            for_ceo("is-3f2a", "Retry a refused request", None),
            for_ceo(
                "is-7a20",
                "Open the pull request",
                Some(
                    "The pull request is open and its checks pass. It needs \
                     your review before it merges.",
                ),
            ),
        ],
        ..heiko_agents::Overview::default()
    }
}

/// Work that homelab asked ceo for, with ceo's reply once there is one.
fn for_ceo(
    issue: &str,
    title: &str,
    reply: Option<&str>,
) -> heiko_ui_plugin::agents::Handoff {
    use heiko_ui_plugin::agents::{Delivery, Handoff};

    let agent = |owner: OwnerId| owner.agent().expect("an agent");
    Handoff {
        sender: agent(homelab()).into(),
        recipient: agent(heiko_ui_plugin::sample::CEO),
        title: title.into(),
        delivery: Delivery::Assigned {
            issue: issue.to_owned().try_into().expect("an issue id"),
            answer: reply.map(|text| text.try_into().expect("a short reply")),
        },
    }
}

fn agents(ws: &mut HeadlessWorkspace, host: &DemoHost, at: AgentsAt) {
    use heiko_agents::{
        Agent,
        Status,
        Trigger,
        TriggerKind,
        event::{Batch, Event, Kind},
    };

    let now = heiko_agents::shown::now();
    let main = rid("agent-pr-triage");
    let mut overview = team();
    overview.agents.insert(
        0,
        Agent {
            id: "0199b283-f06a-722b-8c75-476700ee3488"
                .to_owned()
                .try_into()
                .unwrap(),
            name: "pr-triage".into(),
            purpose: "Triages incoming pull requests and summarizes diffs."
                .into(),
            status: Status::Working,
            triggers: vec![Trigger {
                name: "pulls".into(),
                kind: TriggerKind::Poll(heiko_ui_plugin::agents::PollStatus {
                    action: heiko_agents::TimerAction::Wake,
                    source: "mcp__github__list_pull_requests".into(),
                    every: "5m".parse().unwrap(),
                    next: Some(now + 60),
                    error: None,
                }),
                last: Some(now - 240),
            }],
            used_today: 42_000,
            grant: heiko_agents::DailyGrant {
                since: 0,
                tokens: 0,
            },
            queued: 0,
            last: None,
            settings: heiko_agents::Settings {
                model: Some(heiko_agents::default_model()),
                ..heiko_agents::Settings::default()
            },
            chat: Some(main.0.to_string()),
            secrets: Default::default(),
            sandbox: None,
            notices: Vec::new(),
            scheduled: Vec::new(),
        },
    );
    let owner = overview.agents[0].id.scope();
    let owners = ws.synced.catalog.owners.as_mut().expect("demo catalog");
    let keeper = overview.agents[1].clone();
    if at.app().is_some() {
        let id: heiko_ui_plugin::agents::AgentId =
            "0199b283-f06a-722b-8c75-476700ee1003"
                .to_owned()
                .try_into()
                .unwrap();
        owners
            .agents
            .insert(id, heiko_ui_state::catalog::OwnerInfo::new("sales"));
        let busy = at == AgentsAt::AppBusy;
        overview.apps.push(customers_app(id, busy));
        overview
            .chats
            .push(customers_chat(id, busy.then_some(overview.agents[0].id)));
        overview.agents.push(Agent {
            id,
            name: "sales".into(),
            purpose: "Keeps track of customers and who to call next.".into(),
            chat: None,
            ..keeper.clone()
        });
    }
    let sales = overview.agents.last().expect("demo agents").id.scope();
    owners.agents.insert(
        overview.agents[0].id,
        heiko_ui_state::catalog::OwnerInfo::new("pr-triage"),
    );
    pin_plugin_data(ws, host, heiko_agents::NAME, PluginValue::typed(overview));
    if at.app().is_some() {
        let busy = at == AgentsAt::AppBusy;
        let seat = sales_seat(sales, busy);
        let _ = ws.apply(&HostUpdate::Run(Box::new(seat)), 0);
    }

    let batch = Batch::from(Event {
        trigger: "pulls".into(),
        kind: Kind::Poll,
        id: "pulls:412".into(),
        at: now - 75,
        data: json!({
            "number": 412,
            "title": "Fold the plugins tree on narrow windows",
            "author": "cfcosta",
        }),
    });
    let input = batch.input(0);
    let messages = [
        user_msg("Watch new pull requests on heiko-agent and label them."),
        Message::User(UserMessage {
            source: heiko_ai::message::InputSource::Events(Box::new(
                input.card,
            )),
            content: UserContent::Text(input.text),
            timestamp: 0,
        }),
        assistant_msg(
            heiko_agents::default_model(),
            "#412 is small and UI only: labelled area/ui.",
        ),
    ];
    let mut conversation = RunView::from_messages(
        main.clone(),
        "pr-triage",
        "coder",
        heiko_agents::default_model(),
        &messages,
    );
    conversation.owner = owner;
    conversation.status = RunStatus::Running;
    let _ = ws.apply(&HostUpdate::Run(Box::new(conversation)), 0);

    let agent_page = |page: &str| Route::Plugin {
        plugin: heiko_agents::NAME.to_owned(),
        page: page.to_owned(),
        params: Default::default(),
    };
    let route = match at {
        AgentsAt::Overview => agent_page(heiko_agents::ui::OVERVIEW),
        AgentsAt::Conversation => Route::Run(main),
        AgentsAt::New => agent_page(heiko_agents::ui::NEW),
        AgentsAt::Home => {
            let _ = ws.select_owner(owner);
            Route::Home
        }
        AgentsAt::App(_) | AgentsAt::AppBusy => {
            nav(ws, Route::Run(main));
            ws.settle_tab(false, 1);
            let _ = ws.select_owner(sales);
            Route::Plugin {
                plugin: heiko_agents::NAME.to_owned(),
                page: "app".to_owned(),
                params: [("app".to_owned(), "customers".to_owned())].into(),
            }
        }
    };
    nav(ws, route);
    ws.settle_tab(at.app().is_some(), 2);
    if let Some(size) = at.app()
        && let Some(app) = Thing::of(ws.route())
    {
        ws.resize_tab(&app, size, 3);
    }
}

/// Where `sales` works on its answers in the chat of Customers.
const SALES_SEAT: &str = "0199b283-f06a-722b-8c75-476700ee3001";

/// A script that ran, and what it wrote.
fn press(id: &str, code: &str, title: &str) -> [Message; 2] {
    let call = AssistantBlock::ToolCall(ToolCall {
        id: id.into(),
        name: heiko_codemode::description::NAME.into(),
        arguments: [("code".to_owned(), json!(code))].into_iter().collect(),
        arguments_error: None,
    });
    let result = Message::ToolResult(ToolResultMessage {
        tool_call_id: id.into(),
        tool_name: heiko_codemode::description::NAME.into(),
        content: vec![InputBlock::Text(TextContent {
            text: format!("Script completed\nOutput:\n{title}"),
            text_signature: None,
        })],
        details: None,
        meter: None,
        is_error: false,
        timestamp: 0,
    });
    let Message::Assistant(mut reply) =
        assistant_msg(heiko_agents::default_model(), "")
    else {
        unreachable!("an assistant's message")
    };
    reply.content = vec![call];
    reply.stop_reason = AiStop::ToolUse;
    [Message::Assistant(reply), result]
}

/// What `sales` hears in the chat of Customers, as its turn `turn`.
fn heard(turn: u32, text: &str) -> Message {
    let time = "10:32:00".to_owned();
    Message::User(UserMessage {
        source: heiko_ai::message::InputSource::Events(Box::new(EventCard {
            span: time.clone(),
            events: vec![EventPreview {
                kind: EventKind::App,
                trigger: "customers".into(),
                id: turn_event(turn),
                time,
            }],
            omitted: 0,
        })),
        content: UserContent::Text(text.into()),
        timestamp: 0,
    })
}

fn turn_event(turn: u32) -> String {
    format!("customers:{turn}")
}

const ADDED: &str = "Tern Studio is in **Customers** as a lead.";
const MOVED: &str = "Orbit Freight has a follow-up on October 3: ask about \
                     the pilot dates.";

/// The session where `sales` works on its answers, with the scripts that
/// pressed the app's buttons. `customers_app` remembers the same steps.
fn sales_seat(owner: OwnerId, busy: bool) -> heiko_ui_state::view::RunView {
    let says = |text| assistant_msg(heiko_agents::default_model(), text);
    let [new, added] = press(
        "call_add",
        "local saved = tools.app_press({target=app.target, page=5, button=1, \
         fields={name='Tern Studio', contact='Rui Costa', value='12900'}})\n\
         text(saved.changed)",
        "Tern Studio",
    );
    let [set, moved] = press(
        "call_follow_up",
        "local saved = tools.app_press({target=app.target, page=5, button=1, \
         fields={follow_up='2026-10-03', note='Ask about the pilot dates'}})\n\
         text(saved.changed)",
        "Orbit Freight",
    );
    let mut messages = vec![
        heard(1, "Add Tern Studio"),
        new,
        added,
        says(ADDED),
        heard(2, "Remind me on Saturday"),
        set,
        moved,
        says(MOVED),
    ];
    if busy {
        messages.push(heard(3, "Who has had no contact this month?"));
        messages.extend(press(
            "call_quiet",
            "text(#tools.app_read({app='customers'}).records)",
            "8",
        ));
    }
    let mut seat = heiko_ui_state::view::RunView::from_messages(
        rid(SALES_SEAT),
        "sales",
        "coder",
        heiko_agents::default_model(),
        &messages,
    );
    seat.owner = owner;
    seat.status = if busy {
        RunStatus::Running
    } else {
        RunStatus::Finished(StopReason::Stop)
    };
    seat
}

/// The chat beside Customers. With `next`, `sales` still works on an
/// answer and `next` answers after it.
fn customers_chat(
    sales: heiko_ui_plugin::agents::AgentId,
    next: Option<heiko_ui_plugin::agents::AgentId>,
) -> AppChat {
    let orbit = About {
        app: "customers".to_owned().try_into().expect("an app id"),
        page: "Customers".to_owned().try_into().expect("a page title"),
        record: "customer-2".to_owned().try_into().expect("a record key"),
        title: "Orbit Freight".into(),
    };
    let person = |text: &str| Said::Person { text: text.into() };
    let steps = |turn| Steps {
        run: rid(SALES_SEAT),
        event: turn_event(turn),
    };
    let answer = |text: &str, turn: Option<u32>| Said::Agent {
        agent: sales,
        name: "sales".into(),
        text: text.into(),
        steps: turn.map(steps),
    };
    let changed = |how| Said::Changed {
        editor: Editor::Agent {
            agent: sales,
            step: None,
        },
        name: Some("sales".into()),
        how,
    };
    let mut said = vec![
        ("09-30 16:05", changed(Edit::Made)),
        (
            "09:12",
            person("Can I see the next follow-ups in one place?"),
        ),
        ("09:20", changed(Edit::Changed)),
        (
            "09:20",
            answer("Yes: **Follow-ups** lists them by date.", None),
        ),
        (
            "10:30",
            person(
                "Met Rui Costa from Tern Studio at the fair. Around \
                 $12,900, add them.",
            ),
        ),
        ("10:31", answer(ADDED, Some(1))),
        (
            "10:32",
            person(&write_about(
                "They want to talk about the pilot. Remind me on Saturday.",
                &[orbit],
            )),
        ),
        ("10:32", answer(MOVED, Some(2))),
        (
            "11:00",
            Said::App {
                text: "Two follow-ups are due today.".into(),
            },
        ),
    ];
    if next.is_some() {
        said.push((
            "11:04",
            person(
                "@sales who has had no contact this month? @pr-triage check \
                 whether the export has that column.",
            ),
        ));
    }
    let turns = next.into_iter().flat_map(|next| {
        [
            ChatTurn {
                agent: sales,
                steps: Some(steps(3)),
            },
            ChatTurn {
                agent: next,
                steps: None,
            },
        ]
    });
    let messages: Vec<_> = (1..)
        .zip(said)
        .map(|(number, (when, said))| ChatMessage {
            number,
            at: 1_790_000_000,
            when: when.into(),
            said,
        })
        .collect();
    AppChat {
        app: "customers".to_owned().try_into().expect("an app id"),
        seen: messages.last().map_or(0, |last| last.number),
        messages,
        earlier: false,
        turns: turns.collect(),
        answers: Some(sales),
        sessions: vec![rid(SALES_SEAT)],
    }
}

/// heiko's first page at one point in its life: the Company app as it
/// draws what it reads in `company-contexts.json`, with the same team.
fn company(ws: &mut HeadlessWorkspace, host: &DemoHost, at: &str) {
    let read = |text: &str| -> serde_json::Value {
        serde_json::from_str(text).expect("the fixture is JSON")
    };
    let view = read(include_str!("../fixtures/company-pages.json"));
    let ctx = read(include_str!("../fixtures/company-contexts.json"));
    let ids = [
        heiko_ui_plugin::sample::CEO.agent().expect("an agent"),
        demo_agent("0199b283-f06a-722b-8c75-476700ee1011"),
        demo_agent("0199b283-f06a-722b-8c75-476700ee1012"),
        demo_agent("0199b283-f06a-722b-8c75-476700ee1013"),
    ];
    let mut overview = team();
    let model = overview.agents[0].clone();
    let listed = ctx[at]["agents"].as_array().expect("the team");
    overview.handoffs.clear();
    overview.agents = ids
        .into_iter()
        .zip(listed)
        .map(|(id, agent)| heiko_agents::Agent {
            id,
            name: agent["name"].as_str().expect("a name").into(),
            purpose: agent["purpose"].as_str().expect("a purpose").into(),
            used_today: agent["used_today"].as_u64().expect("tokens"),
            status: if agent["status"] == "working" {
                heiko_agents::Status::Working
            } else {
                heiko_agents::Status::Waiting
            },
            chat: None,
            ..model.clone()
        })
        .collect();
    let owners = ws.synced.catalog.owners.as_mut().expect("demo catalog");
    owners.agents = overview
        .agents
        .iter()
        .map(|agent| {
            let info = heiko_ui_state::catalog::OwnerInfo::new(&agent.name);
            (agent.id, info)
        })
        .collect();
    let ceo = ids[0];
    let app = |id: &str, version: &str, view: &serde_json::Value| {
        serde_json::from_value::<heiko_ui_plugin::agents::apps::App>(json!({
            "servers": {},
            "target": {"app": id, "version": version},
            "installation": version,
            "can_revert": false,
            "made_by": ceo,
            "edited": {
                "at": 1_790_000_000, "by": {"kind": "agent", "agent": ceo},
            },
            "view": view,
            "changes": [],
        }))
        .expect("the demo's app is an app")
    };
    overview.apps.push(app(
        "company",
        "0199b283-f06a-722b-8c75-476700ee2011",
        &view[at],
    ));
    if at != "question" {
        overview.apps.push(customers_app(ids[3], false));
    }
    overview.chats.push(AppChat {
        app: "company".to_owned().try_into().expect("an app id"),
        seen: 0,
        messages: Vec::new(),
        earlier: false,
        turns: Vec::new(),
        answers: Some(ceo),
        sessions: Vec::new(),
    });
    pin_plugin_data(ws, host, heiko_agents::NAME, PluginValue::typed(overview));
    let _ = ws.select_owner(ceo.scope());
    nav(ws, Route::company());
    ws.settle_tab(true, 1);
}

fn demo_agent(id: &str) -> heiko_ui_plugin::agents::AgentId {
    id.to_owned().try_into().expect("an agent's id")
}

/// The Customers example that ships with the heiko-apps skill, as its
/// `app.view` draws it with a few records.
fn customers_app(
    sales: heiko_ui_plugin::agents::AgentId,
    asks: bool,
) -> heiko_ui_plugin::agents::apps::App {
    let view: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/customers-app.json"))
            .expect("the app's view is JSON");
    let by = |call| {
        json!({
            "kind": "agent", "agent": sales,
            "step": {"run": SALES_SEAT, "call": call},
        })
    };
    let servers = if asks {
        json!({"calendar": false})
    } else {
        json!({})
    };
    serde_json::from_value(json!({
        "servers": servers,
        "target": {
            "app": "customers",
            "version": "0199b283-f06a-722b-8c75-476700ee2001",
        },
        "installation": "0199b283-f06a-722b-8c75-476700ee2002",
        "can_revert": true,
        "made_by": sales,
        "edited": {"at": 1_790_000_000, "by": {"kind": "agent", "agent": sales}},
        "view": view,
        "changes": [
            {
                "at": 1_790_000_000, "page": "New customer",
                "by": by("call_add/2"),
                "records": [{
                    "page": "Customers", "record": "customer-8",
                    "title": "Tern Studio",
                }],
            },
            {
                "at": 1_790_000_300, "page": "New customer",
                "by": by("call_follow_up/2"),
                "records": [{
                    "page": "Customers", "record": "customer-2",
                    "title": "Orbit Freight",
                }],
            },
        ],
    }))
    .expect("the demo's app is an app")
}

fn seed_turn(ws: &mut HeadlessWorkspace, run: &RunId, turn: u32, used: u64) {
    let _ = ws.apply(
        &HostUpdate::Event(RunEvent::TurnStart {
            run: run.clone(),
            turn,
        }),
        0,
    );
    let _ = ws.apply(
        &HostUpdate::Event(RunEvent::TurnEnd {
            run: run.clone(),
            turn,
            usage: Usage {
                input: used,
                output: 420,
                total_tokens: used + 420,
                ..Usage::default()
            },
        }),
        0,
    );
}

fn open_background_commands(ws: &mut HeadlessWorkspace) {
    ensure_retry_after(ws);
    let run = run_id();
    if !has_tool_call(ws, &run, "bg1") {
        let turn_offset = ws
            .synced
            .runs
            .iter()
            .find(|v| v.id == run)
            .map_or(0, |v| v.turn);
        for (_, mut update) in background_script() {
            if turn_offset > 0
                && let heiko_ui_state::view::RunUpdate::Event(
                    RunEvent::TurnStart { turn, .. }
                    | RunEvent::TurnEnd { turn, .. },
                ) = &mut update
            {
                *turn += turn_offset;
            }
            if let Some(view) = ws.synced.runs.iter_mut().find(|v| v.id == run)
            {
                view.update(update);
            }
        }
        for ended in background_ends() {
            let _ = ws.apply(
                &HostUpdate::CallEnded {
                    run: run.clone(),
                    ended,
                },
                0,
            );
        }
    }
    nav(ws, Route::Run(run));
}

fn open_vcs_log(ws: &mut HeadlessWorkspace) {
    ensure_retry_after(ws);
    let run = run_id();
    if !has_tool_call(ws, &run, LOG_CALL) {
        ensure_empty_seeded(ws, &run, 5, 81_000, None);
        apply_tool_call(
            ws,
            &run,
            LOG_CALL,
            "vcs_log",
            json!({}),
            crate::change_log(),
            false,
        );
    }
    set_ui_state(
        ws,
        heiko_vcs::ui::NAME,
        heiko_vcs::ui::pick_key(&run, LOG_CALL),
        json!(LOG_PICKED),
    );
    nav(ws, Route::Run(run));
}

fn open_vcs_card(ws: &mut HeadlessWorkspace, call: &str, file: &str) {
    ensure_retry_after(ws);
    let run = run_id();
    if !has_tool_call(ws, &run, call) {
        ensure_empty_seeded(ws, &run, 5, 81_000, None);
        let (tool, args, output) = match call {
            STATUS_CALL => ("vcs_status", json!({}), crate::change_status()),
            SHOW_CALL => (
                "vcs_show",
                json!({ "change": "onvkmqwo" }),
                crate::change_show(),
            ),
            DIFF_CALL => (
                "vcs_diff",
                json!({ "change": "szmltytw" }),
                crate::change_diff(),
            ),
            COMMIT_CALL => (
                "vcs_commit",
                json!({
                    "message": "feat(heiko-ai): honor retry-after on 429 and 503",
                    "paths": ["crates/heiko-ai/src"],
                }),
                crate::change_commit(),
            ),
            _ => unreachable!("unknown vcs card call {call}"),
        };
        apply_tool_call(ws, &run, call, tool, args, output, false);
    }
    set_ui_state(
        ws,
        heiko_vcs::ui::NAME,
        format!("{}.open", heiko_vcs::ui::file_id(&run, call, file)),
        json!(true),
    );
    nav(ws, Route::Run(run));
}

fn open_uploads(ws: &mut HeadlessWorkspace) {
    ensure_retry_after(ws);
    let run = run_id();
    if ws.synced.runs.iter().any(|r| r.id == run && r.turn == 0) {
        seed_turn(ws, &run, 1, 12_400);
    }
    let _ = ws.apply(
        &HostUpdate::Event(RunEvent::Steered {
            source: heiko_ai::message::InputSource::Person,
            run: run.clone(),
            text: "This is what the dashboard shows after the change: the \
                   p99 still climbs on the third attempt."
                .into(),
            request: None,
        }),
        0,
    );
    let _ = ws.apply(
        &HostUpdate::Pictures {
            run: run.clone(),
            pictures: vec![crate::upload()],
        },
        0,
    );
    nav(ws, Route::Run(run));
}

fn has_tool_call(ws: &HeadlessWorkspace, run: &RunId, call_id: &str) -> bool {
    ws.synced.runs.iter().any(|r| {
        &r.id == run
            && r.items.iter().any(|item| {
                matches!(item, heiko_ui_state::view::Item::Tool(c) if c.call_id == call_id)
            })
    })
}

fn open_codemode(ws: &mut HeadlessWorkspace) {
    use heiko_codemode::result::digest;

    ensure_retry_after(ws);
    let run = run_id();
    let call = "call_codemode";
    if !has_tool_call(ws, &run, call) {
        ensure_empty_seeded(
            ws,
            &run,
            1,
            16_800,
            Some(
                "Check the workspace layout, README, and current jj status \
                 before touching the retry policy.",
            ),
        );
        let read = |path: &str, text: &str| {
            let count = text.lines().count();
            let details = json!({
                "kind": "text", "complete": true, "offset": 1,
                "returned_lines": count, "total_lines": count,
            });
            let mut value = details.clone();
            value["path"] = json!(path);
            value["text"] = json!(text);
            (
                "read",
                json!({ "path": path }),
                text.to_owned(),
                Some(details),
                value,
            )
        };
        let grep = |pattern: &str, path: &str, text: &str| {
            (
                "grep",
                json!({ "pattern": pattern, "path": path }),
                text.to_owned(),
                None,
                json!(text),
            )
        };
        let entries = json!([
            { "name": "architecture.md", "kind": "file", "size": 6_140 },
            { "name": "decisions", "kind": "dir", "items": 75 },
            { "name": "reference", "kind": "dir", "items": 12 },
        ]);
        let change = |id: &str, commit: &str, wc: bool| {
            let mut c = crate::vcs_change(id, commit, "");
            c["empty"] = json!(wc);
            c["immutable"] = json!(!wc);
            c["working_copy"] = json!(wc);
            c["bookmarks"] = if wc { json!([]) } else { json!(["main"]) };
            c
        };
        let status = json!({
            "working_copy": change("qystttnmlrkzqyqvvkvyxqkmnlpwnwoy", "1b7a0c3d9e2f4a6b8c0d1e2f3a4b5c6d7e8f9a0b", true),
            "parents": [change("wnszvrqpkkwkvqttmlnrmzxsqvoyspum", "9c41d2e7f0a35b6c8d9e0f1a2b3c4d5e6f7a8b9c", false)],
            "changes": [], "conflicts": [], "too_large": [], "diff": "", "truncated": false,
        });
        let emit = |ws: &mut HeadlessWorkspace,
                    call_id: &str,
                    code: &str,
                    made: Vec<(&str, Value, String, Option<Value>, Value)>,
                    wall_ms: u64| {
            let rows: Vec<Value> = made
                .iter()
                .enumerate()
                .map(|(n, (tool, args, text, details, value))| {
                    json!({
                        "id": format!("{call_id}/{}", n + 1),
                        "name": tool, "args": args.to_string(),
                        "status": "ok", "ms": 8, "error": null,
                        "cost": null, "usage_uncertain": false,
                        "result": { "text": text, "details": details, "value": digest(value) },
                    })
                })
                .collect();
            let output: Vec<Value> = made
                .iter()
                .map(|(_, _, _, _, v)| match v {
                    Value::String(t) => json!({ "kind": "text", "text": t }),
                    val => json!({ "kind": "json", "value": val }),
                })
                .collect();
            let mut result = heiko_agent::tool::ToolOutput::text(
                "Script completed\nWall time 0.04 seconds\nOutput:\n",
            );
            result.details = Some(json!({
                "calls": rows, "complete": true, "output": output,
                "store": null, "usage": Usage::default(), "wall_ms": wall_ms,
            }));
            apply_tool_call(
                ws,
                &run,
                call_id,
                heiko_codemode::description::NAME,
                json!({ "code": code }),
                result,
                false,
            );
        };
        emit(
            ws,
            call,
            "text(tools.read({path='README.md'}))\n\
             text(tools.read({path='Cargo.toml'}))\n\
             text(tools.ls({path='docs'}))\ntext(tools.vcs_status({}))",
            vec![
                read(
                    "README.md",
                    "# heiko-agent\n\nCoding agent over the OpenAI Responses API \
                     with per-chat jj workspaces.\n\n## Tests\n\n\
                     Run `cargo nextest run --release`.",
                ),
                read(
                    "Cargo.toml",
                    "[workspace]\nmembers = [\"crates/heiko-ai\", \
                     \"crates/heiko-agent\"]\nresolver = \"3\"",
                ),
                (
                    "ls",
                    json!({ "path": "docs" }),
                    "architecture.md\ndecisions/\nreference/".into(),
                    Some(json!({
                        "dir": "/home/me/heiko-agent/docs",
                        "entries": entries, "truncated": false,
                    })),
                    json!({ "entries": entries, "path": "docs" }),
                ),
                (
                    "vcs_status",
                    json!({}),
                    "The working copy has no changes.".into(),
                    Some(status.clone()),
                    status,
                ),
            ],
            35,
        );
        let _ = ws.apply(
            &HostUpdate::Event(RunEvent::TextDelta {
                run: run.clone(),
                delta: "The tests run with `cargo nextest run --release`, and \
                        the working copy is clean on main. I'll find every \
                        place the retry loop reads a header."
                    .into(),
            }),
            0,
        );
        emit(
            ws,
            "call_codemode_2",
            "for _, p in {'retry_after', 'Retry-After', 'RetryPolicy'} do\n\
             \ttext(tools.grep({pattern=p, path='crates/heiko-ai/src'}))\nend",
            vec![
                grep(
                    "retry_after",
                    "crates/heiko-ai/src",
                    "crates/heiko-ai/src/client.rs:88:     let hint = retry_after(&response);\n\
                     crates/heiko-ai/src/client.rs:104:     retry_after: hint,",
                ),
                grep(
                    "Retry-After",
                    "crates/heiko-ai/src",
                    "crates/heiko-ai/src/http.rs:212:     .get(\"Retry-After\")",
                ),
                grep(
                    "RetryPolicy",
                    "crates/heiko-ai/src",
                    "crates/heiko-ai/src/retry.rs:5: pub struct RetryPolicy {\n\
                     crates/heiko-ai/src/client.rs:91:     policy: &RetryPolicy,",
                ),
                read("crates/heiko-ai/src/http.rs", "fn retry_after() {}"),
                read("crates/heiko-ai/src/client.rs", "fn send() {}"),
            ],
            52,
        );
    }
    set_ui_state(
        ws,
        heiko_codemode::PLUGIN,
        format!("{}.open", heiko_codemode::ui::calls_key(call)),
        json!(true),
    );
    nav(ws, Route::Run(run));
}

fn open_skill(ws: &mut HeadlessWorkspace) {
    ensure_retry_after(ws);
    let run = run_id();
    let call = "call_skill";
    if !has_tool_call(ws, &run, call) {
        ensure_empty_seeded(
            ws,
            &run,
            1,
            14_200,
            Some("Draft the v0.4 release notes from the commits since v0.3."),
        );
        let fixture = luau_fixture(luau_names::SKILLS, "skill");
        let text = fixture["text"].as_str().unwrap_or_default().to_owned();
        let details = Some(json!({
            "plugin": luau_names::SKILLS,
            "value": fixture["value"],
            "step": fixture["step"],
            "kind": "look",
        }));
        apply_tool_call(
            ws,
            &run,
            call,
            "skill",
            json!({ "name": "release-notes" }),
            heiko_agent::tool::ToolOutput {
                details,
                ..heiko_agent::tool::ToolOutput::text(text)
            },
            false,
        );
    }
    nav(ws, Route::Run(run));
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
            let params = query_str
                .split('&')
                .filter(|pair| !pair.is_empty())
                .map(|pair| match pair.split_once('=') {
                    Some((k, v)) => (k.to_owned(), v.to_owned()),
                    None => (pair.to_owned(), String::new()),
                })
                .collect();
            nav(
                ws,
                Route::Plugin {
                    plugin: plugin.to_owned(),
                    page: page.to_owned(),
                    params,
                },
            );
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use heiko_crdt::ReplicaId;
    use heiko_ui_state::{view::Item, workspace::headless::HeadlessWorkspace};

    use super::*;

    #[test]
    fn background_commands_advances_turn_on_non_empty_run() {
        let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([1; 16]));
        ensure_retry_after(&mut ws);
        let run = run_id();
        seed_turn(&mut ws, &run, 1, 12_000);

        open_background_commands(&mut ws);
        let view = ws
            .synced
            .runs
            .iter()
            .find(|v| v.id == run)
            .expect("retry-after run");
        let turns: Vec<u32> = view
            .items
            .iter()
            .filter_map(|item| match item {
                Item::TurnEnd { turn, .. } => Some(*turn),
                _ => None,
            })
            .collect();
        assert_eq!(turns, vec![1, 2]);
        assert!(has_tool_call(&ws, &run, "bg1"));
    }

    #[test]
    fn vcs_screens_insert_tool_calls_on_non_empty_run() {
        let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([1; 16]));
        ensure_retry_after(&mut ws);
        let run = run_id();
        seed_turn(&mut ws, &run, 1, 12_000);
        open_vcs_log(&mut ws);
        assert!(has_tool_call(&ws, &run, LOG_CALL));

        for (call_id, file) in [
            (STATUS_CALL, SHOW_FILE),
            (SHOW_CALL, SHOW_FILE),
            (DIFF_CALL, DIFF_FILE),
            (COMMIT_CALL, DIFF_FILE),
        ] {
            let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([1; 16]));
            ensure_retry_after(&mut ws);
            let run = run_id();
            seed_turn(&mut ws, &run, 1, 12_000);
            open_vcs_card(&mut ws, call_id, file);
            assert!(
                has_tool_call(&ws, &run, call_id),
                "vcs card should insert tool call {call_id}"
            );
        }
    }
}
