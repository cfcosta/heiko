//! The demo's screens by name, for `--open` and Rune screen tests: each one
//! opens the headless workspace on a named route in the state it names.

use std::{collections::BTreeMap, sync::Arc};

use heiko_agent::{event::RunEvent, tool::RunId};
use heiko_ai::message::{
    AssistantBlock,
    AssistantMessage,
    Message,
    StopReason as AiStop,
    TextContent,
    Usage,
    UserContent,
    UserMessage,
};
use heiko_luau_plugins::names as luau_names;
use heiko_ui_plugin::{PluginValue, UiEvent};
use heiko_ui_state::{
    pairing::PairStep,
    route::{IssuesView, Route},
    setup::SetupStep,
    update::HostUpdate,
    workspace::headless::HeadlessWorkspace,
};
use serde_json::{Value, json};

use crate::*;

/// Opens a screen of the demo on the headless workspace, with what it needs
/// from the demo's host.
pub type Screen = fn(&mut HeadlessWorkspace, &DemoHost);

const MEMORY_STEP: &str = "import";

fn nav(ws: &mut HeadlessWorkspace, route: Route) {
    let _ = ws.navigate(route);
}

fn rid(id: &str) -> RunId {
    RunId(Arc::from(id))
}

fn user_msg(body: impl Into<String>) -> Message {
    Message::User(UserMessage {
        content: UserContent::Text(body.into()),
        timestamp: 0,
    })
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
    // Inbox variants
    ("inbox", open_inbox),
    ("inbox-ask", open_inbox),
    ("inbox-stopped", open_inbox),
    ("inbox-land", open_inbox),
    ("inbox-move", open_inbox),
    ("inbox-pr", open_inbox),
    ("inbox-issues", open_inbox),
    ("inbox-rule", open_inbox),
    ("inbox-server", open_inbox),
    ("inbox-done", |ws, _| {
        nav(
            ws,
            Route::Inbox {
                done: true,
                item: None,
            },
        );
    }),
    // Phone top-level tabs & runs
    ("runs", |ws, _| nav(ws, Route::Runs)),
    ("more", |ws, _| nav(ws, Route::More)),
    ("run", open_run),
    ("repositories", open_repositories),
    ("repository-open", open_repositories),
    // Every project's open runs (ADR 0080).
    ("active", |ws, _| {
        ensure_retry_after(ws);
        nav(ws, Route::Active);
    }),
    ("workspace", |ws, _| open_workspace_clean(ws)),
    ("workspace-clean", |ws, _| open_workspace_clean(ws)),
    ("workspace-dirty", |ws, _| open_workspace_dirty(ws, false)),
    ("workspace-queued", |ws, _| open_workspace_dirty(ws, true)),
    ("workspace-conflict", |ws, _| open_workspace_conflict(ws)),
    ("land", open_land),
    ("land-repositories", |ws, _| {
        nav(ws, Route::Run(rid("rotation-jitter")))
    }),
    ("history", |ws, _| nav(ws, Route::History)),
    ("plugins", |ws, _| nav(ws, Route::Plugins)),
    ("plugins-memory", |ws, _| luau_entry(ws, luau_names::MEMORY)),
    ("plugins-compaction", |ws, _| {
        luau_entry(ws, luau_names::COMPACTION)
    }),
    ("models", |ws, _| nav(ws, Route::Models)),
    // The Models screen with a provider that is set up and cannot run:
    // its models are listed off, with why, which its panel says under
    // the path that was saved.
    ("models-not-ready", |ws, host| {
        let path = "/opt/claude/bin/claude";
        let reason = format!("Configured binary `{path}` was not found");
        cli_panel(
            ws,
            host,
            path,
            heiko_cli_agent::config::CliData {
                enabled: true,
                error: Some(reason.clone()),
                ..Default::default()
            },
        );
        ws.synced.catalog.models.unready =
            vec![heiko_ui_state::models::UnreadyProvider {
                id: heiko_claude_code::NAME.to_owned(),
                label: heiko_claude_code::LABEL.to_owned(),
                reason,
                models: heiko_claude_code::plan_models(),
            }];
        nav(ws, Route::Models);
    }),
    // The Models screen with a provider whose CLI runs from a saved path.
    ("models-cli-path", |ws, host| {
        let path = "/opt/claude/bin/claude";
        cli_panel(
            ws,
            host,
            path,
            heiko_cli_agent::config::CliData {
                available: true,
                binary_path: Some(path.to_owned()),
                version: Some("2.1.0".to_owned()),
                model_count: heiko_claude_code::plan_models().len(),
                error: None,
                enabled: true,
            },
        );
        let _ = ws.navigate(Route::Models);
    }),
    // The accounts' own page, which a phone opens from its Models
    // screen; a wider window draws the Models screen for it.
    ("accounts", |ws, _| {
        nav(ws, Route::Models);
        nav(ws, Route::Accounts);
    }),
    ("compare", open_compare),
    ("new", open_new_run),
    ("new-run", open_new_run),
    // Memory & Constitution & Suggestions & MCP & Skills
    ("memory", |ws, _| {
        memory_at(ws, Some("heiko-agent"), "notes")
    }),
    ("memory-you", |ws, _| memory_at(ws, None, "notes")),
    ("memory-note", |ws, _| {
        navigate_luau_link(
            ws,
            heiko_luau_plugins::ui::project_page_link(
                luau_names::MEMORY,
                "notes",
                "heiko-agent",
            )
            .param("note", "0"),
        );
    }),
    ("memory-import-setup", |ws, _| {
        setup_at(
            ws,
            SetupStep::Plugin {
                plugin: heiko_luau_plugins::NAME,
                step: MEMORY_STEP,
            },
        );
    }),
    ("memory-import-banner", |ws, _| {
        memory_at(ws, Some("docbert"), "notes")
    }),
    ("suggestions", |ws, _| {
        luau_project_page(
            ws,
            luau_names::SUGGESTIONS,
            "suggested",
            "heiko-agent",
        )
    }),
    ("mcp", |ws, _| {
        plugin_page(ws, heiko_mcp::NAME, "servers", "project")
    }),
    ("mcp-add", open_mcp_add),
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
    // Background commands & Ask & PR
    ("background-commands", |ws, _| open_background_commands(ws)),
    ("ask", |ws, _| ask_at(ws, "ask")),
    ("ask-note", |ws, _| ask_at(ws, "ask-note")),
    ("ask-review", |ws, _| ask_at(ws, "ask-review")),
    ("outputs", |ws, _| outputs_at(ws, "outputs")),
    ("outputs-saved", |ws, _| outputs_at(ws, "saved")),
    ("outputs-page", |ws, _| {
        luau_project_page(ws, luau_names::OUTPUTS, "outputs", "heiko-agent")
    }),
    ("pr", |ws, _| open_pr(ws, pull_request())),
    ("pr-opened", |ws, _| open_pr(ws, opened_pull_request())),
    // Review & ship (ADR 0082)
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
    // Issues
    ("issues", open_issues_board),
    ("issues-board", open_issues_board),
    ("issues-proposed", |ws, host| {
        host.landed();
        let catalog = host.catalog(crate::catalog());
        let _ = ws.apply(&HostUpdate::catalog(catalog), 0);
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
    // Onboarding steps
    ("welcome", open_welcome),
    ("setup", open_welcome),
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
    ("model", |ws, host| {
        chatgpt_at(ws, host, heiko_chatgpt::ui::SignIn::None)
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
        nav(ws, Route::issue("is-3f2a"));
        set_ui_state(
            ws,
            heiko_luau_plugins::NAME,
            "issue-edit.is-3f2a".to_owned(),
            json!(true),
        );
    }),
    ("log", |ws, _| open_vcs_log(ws)),
    ("status", |ws, _| open_vcs_card(ws, STATUS_CALL, SHOW_FILE)),
    ("show", |ws, _| open_vcs_card(ws, SHOW_CALL, SHOW_FILE)),
    ("diff", |ws, _| open_vcs_card(ws, DIFF_CALL, DIFF_FILE)),
    ("commit", |ws, _| open_vcs_card(ws, COMMIT_CALL, DIFF_FILE)),
    ("push", open_run),
    ("pushed", open_run),
    ("uploads", |ws, _| open_uploads(ws)),
    ("scheduled", |ws, _| open_scheduled(ws, "scheduled")),
    ("scheduled-composing", |ws, _| {
        open_scheduled(ws, "composing")
    }),
    ("scheduled-rescheduling", |ws, _| {
        open_scheduled(ws, "rescheduling")
    }),
    ("codemode", |ws, _| open_codemode(ws)),
    ("skill", |ws, _| open_skill(ws)),
    ("todo", |ws, _| open_todo(ws)),
];

fn open_inbox(ws: &mut HeadlessWorkspace, _: &DemoHost) {
    nav(ws, Route::inbox());
}

fn open_run(ws: &mut HeadlessWorkspace, _: &DemoHost) {
    ensure_retry_after(ws);
    nav(ws, Route::Run(run_id()));
}

fn open_repositories(ws: &mut HeadlessWorkspace, _: &DemoHost) {
    ws.project = Some("heiko-agent".into());
    nav(ws, Route::Repositories);
}

fn open_new_run(ws: &mut HeadlessWorkspace, _: &DemoHost) {
    nav(ws, Route::NewRun);
}

fn open_issues_board(ws: &mut HeadlessWorkspace, _: &DemoHost) {
    nav(ws, Route::board());
}

fn open_welcome(ws: &mut HeadlessWorkspace, _: &DemoHost) {
    setup_at(ws, SetupStep::Welcome);
}

fn open_land(ws: &mut HeadlessWorkspace, _: &DemoHost) {
    let run = fork_id();
    nav(ws, Route::Run(run.clone()));
    let _ = ws.apply(
        &HostUpdate::LandingPreview {
            run,
            preview: Ok(landing_preview(true)),
        },
        0,
    );
}

fn open_compare(ws: &mut HeadlessWorkspace, _: &DemoHost) {
    ensure_retry_after(ws);
    let (main, fork) = (run_id(), fork_id());
    let _ = ws.apply(
        &HostUpdate::BranchCode {
            main: main.clone(),
            fork: fork.clone(),
            code: heiko_ui_state::view::CodeState::Ready(branch_code()),
        },
        0,
    );
    nav(ws, Route::Compare { main, fork });
}

fn open_mcp_add(ws: &mut HeadlessWorkspace, _: &DemoHost) {
    plugin_page(ws, heiko_mcp::NAME, "servers", "project");
    let editor_key = ws
        .project
        .as_ref()
        .map_or_else(|| "editor".to_owned(), |p| format!("editor.{}", p.0));
    set_ui_state(
        ws,
        heiko_mcp::NAME,
        editor_key,
        json!({ "editing": null, "problem": null }),
    );
}

fn open_run_investigating(ws: &mut HeadlessWorkspace, _: &DemoHost) {
    let run = rid("last-day-audit");
    if !ws.synced.runs.iter().any(|r| r.id == run) {
        let mut view =
            RunView::new(run.clone(), "Audit the last day", "coder", MODEL)
                .in_repo("heiko-agent")
                .started("today 11:58");
        view.push_user(
            "Hey, I want you to do an audit of the last 24h of changes.",
        );
        view.status = RunStatus::Running;
        let _ = ws.apply(&HostUpdate::Run(Box::new(view)), 0);
    }
    nav(ws, Route::Run(run));
}

fn open_pr(ws: &mut HeadlessWorkspace, pr: PullRequest) {
    ensure_retry_after(ws);
    let run = run_id();
    let _ = ws.apply(
        &HostUpdate::PullRequest {
            run: run.clone(),
            pr: Box::new(pr),
        },
        0,
    );
    nav(ws, Route::PullRequest(run));
}

/// Claude Code's panel as it is with `path` saved as its binary and
/// kept in its field, and `data` what the probe of it said.
fn cli_panel(
    ws: &mut HeadlessWorkspace,
    host: &DemoHost,
    path: &str,
    data: heiko_cli_agent::config::CliData,
) {
    let plugin = heiko_claude_code::NAME;
    pin_plugin_data(ws, host, plugin, PluginValue::typed(data));
    ws.synced.catalog.plugin_settings.insert(
        plugin.to_owned(),
        PluginValue::typed(heiko_cli_agent::config::CliSettings {
            enabled: true,
            binary: Some(path.to_owned()),
        }),
    );
    set_ui_state(
        ws,
        plugin,
        heiko_ui_plugin::tree::draft_key("binary"),
        serde_json::Value::String(path.to_owned()),
    );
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
            &HostUpdate::PluginFold {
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

fn ship_at(ws: &mut HeadlessWorkspace, pr: Option<PullRequest>, agent: &str) {
    ensure_retry_after(ws);
    let run = run_id();
    if let Some(view) = ws.synced.runs.iter_mut().find(|v| v.id == run) {
        view.status = RunStatus::Finished(heiko_agent::event::StopReason::Stop);
    }
    let _ = ws.apply(
        &HostUpdate::RunHeads {
            run: run.clone(),
            heads: run_heads(agent),
        },
        0,
    );
    if let Some(pr) = pr {
        let _ = ws.apply(
            &HostUpdate::PullRequest {
                run: run.clone(),
                pr: Box::new(pr),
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
                run: run.clone(),
                text: text.into(),
                request: None,
            }),
            0,
        );
    }
    seed_turn(ws, run, turn, used);
}

fn ask_at(ws: &mut HeadlessWorkspace, screen: &str) {
    ensure_retry_after(ws);
    let run = run_id();
    let fixture = match screen {
        "ask-note" => "note",
        "ask-review" => "review",
        _ => "ask",
    };
    let state = luau_fixture(luau_names::ASK, fixture);
    let call = &state["state"]["calls"][0];
    let call_id = call["call"].as_str().unwrap_or_default();
    if !has_tool_call(ws, &run, call_id) {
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
    apply_luau_folds(ws, &run, luau(luau_names::ASK, fixture));
    nav(ws, Route::Run(run));
}

fn outputs_at(ws: &mut HeadlessWorkspace, fixture: &str) {
    ensure_retry_after(ws);
    let run = run_id();
    let records = luau_fixture(luau_names::OUTPUTS, fixture);
    apply_luau_folds(ws, &run, luau_records_of(luau_names::OUTPUTS, &records));
    nav(ws, Route::Run(run));
}

fn setup_at(ws: &mut HeadlessWorkspace, step: SetupStep) {
    ws.setup = setup(step);
    if step == SetupStep::Ready {
        ws.set_project_name("heiko");
        let catalog = &mut ws.synced.catalog;
        let additional = heiko_ui_plugin::RepoId("docbert".into());
        if let Some(project) = catalog
            .projects
            .iter_mut()
            .find(|p| p.id.as_str() == "heiko-agent")
        {
            project.name = "heiko".into();
            if !project.repos.contains(&additional) {
                project.repos.push(additional.clone());
            }
        }
        if let Some(repo) =
            catalog.repos.iter_mut().find(|r| r.id == additional)
        {
            repo.project = "heiko-agent".into();
        }
        catalog.projects.retain(|p| p.id.as_str() != "docbert");
    }
    nav(ws, Route::Setup(step));
}

fn chatgpt_at(
    ws: &mut HeadlessWorkspace,
    host: &DemoHost,
    sign_in: heiko_chatgpt::ui::SignIn,
) {
    let data = if matches!(sign_in, heiko_chatgpt::ui::SignIn::None) {
        heiko_chatgpt::ui::Data {
            sign_in,
            accounts: Vec::new(),
        }
    } else {
        chatgpt(sign_in)
    };
    pin_plugin_data(ws, host, heiko_chatgpt::NAME, PluginValue::typed(data));
    setup_at(ws, CHATGPT_STEP);
}

fn github_step(
    ws: &mut HeadlessWorkspace,
    host: &DemoHost,
    state: github::State,
) {
    github_sign_in(ws, host, state);
    setup_at(ws, GITHUB_STEP);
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
        (43, "New run “Retry jitter on 503”", None, 0),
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

fn luau_project_page(
    ws: &mut HeadlessWorkspace,
    plugin: &str,
    page: &str,
    project: &str,
) {
    navigate_luau_link(
        ws,
        heiko_luau_plugins::ui::project_page_link(plugin, page, project),
    );
}

fn memory_at(ws: &mut HeadlessWorkspace, project: Option<&str>, page: &str) {
    let link = match project {
        Some(project) => heiko_luau_plugins::ui::project_page_link(
            luau_names::MEMORY,
            page,
            project,
        ),
        None => heiko_luau_plugins::ui::app_page_link(luau_names::MEMORY, page),
    };
    navigate_luau_link(ws, link);
}

fn luau_entry(ws: &mut HeadlessWorkspace, entry: &str) {
    navigate_luau_link(ws, heiko_luau_plugins::ui::entry_link(entry));
}

fn plugin_page(
    ws: &mut HeadlessWorkspace,
    plugin: &str,
    page: &str,
    scope: &str,
) {
    let mut params =
        BTreeMap::from([(heiko_ui_plugin::SCOPE.to_owned(), scope.to_owned())]);
    if let Some(proj) = ws.project.clone() {
        params.insert("project".to_owned(), proj.0);
    }
    nav(
        ws,
        Route::Plugin {
            plugin: plugin.to_owned(),
            page: page.to_owned(),
            params,
        },
    );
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
            declaration: Box::new(Declaration {
                name: name.into(),
                description: desc.into(),
                uses: Uses::default(),
                settings: None,
                hooks: Hooks::default(),
                ..Default::default()
            }),
            app: None,
            origin: PluginOrigin::User,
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
    let overview = Overview {
        projects: Vec::new(),
        own_project: None,
        title_policy: None,
        commit: Some("4f2a9c1".into()),
        error: None,
        plugins: vec![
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
        ],
    };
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

    let now = heiko_agents::shown::now();
    let main = rid("agent-pr-triage");
    let overview = Overview {
        agents: vec![Agent {
            name: "pr-triage".into(),
            purpose: "Triages incoming pull requests and summarizes diffs."
                .into(),
            status: Status::Working,
            triggers: vec![Trigger {
                name: "pulls".into(),
                kind: TriggerKind::Poll(heiko_agents::Poll {
                    source: "mcp__github__list_pull_requests".into(),
                    every: "5m".parse().unwrap(),
                    poll: heiko_agents::PollSource::Tool {
                        name: "mcp__github__list_pull_requests".into(),
                        args: None,
                    },
                }),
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
            chat: Some(main.0.to_string()),
            secrets: Vec::new(),
            sandbox: None,
            notices: Vec::new(),
            scheduled: Vec::new(),
        }],
        models: ["gpt-6.2-sol", "gpt-6.1-mini", "gpt-5.4", "gpt-5.4-mini"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        ..Overview::default()
    };
    pin_plugin_data(ws, host, heiko_agents::NAME, PluginValue::typed(overview));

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
        user_msg("Watch new pull requests on heiko-agent and label them."),
        user_msg(batch.message(0)),
        assistant_msg(
            heiko_agents::default_model(),
            "#412 is small and UI only: labelled area/ui.",
        ),
    ];
    let project = ws
        .active_project_id()
        .map_or_else(|| "heiko-agent".to_owned(), |id| id.as_str().to_owned());
    let mut conversation = RunView::from_messages(
        main.clone(),
        "pr-triage",
        "coder",
        heiko_agents::default_model(),
        &messages,
    )
    .in_repo(project);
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
        AgentsAt::Home => Route::inbox(),
    };
    nav(ws, route);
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
                    text: None,
                    turn: false,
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

fn open_scheduled(ws: &mut HeadlessWorkspace, name: &str) {
    let run = rid("scheduled-review");
    let mut fixture = luau_fixture(luau_names::SCHEDULE, name);
    let shift =
        heiko_agents::shown::now() - fixture["now"].as_i64().unwrap_or(0);
    for wake in fixture["state"]["waiting"]
        .as_array_mut()
        .into_iter()
        .flatten()
    {
        for field in ["at", "made"] {
            wake[field] = json!(wake[field].as_i64().unwrap_or(0) + shift);
        }
    }
    shift_due(&mut fixture["view"], shift * 1000);
    let woken = fixture["state"]["cards"]
        .as_object()
        .and_then(|cards| cards.keys().next().cloned())
        .unwrap_or_default();

    let messages = [
        user_msg(
            "Open a PR for the retry jitter fix and keep an eye on its review.",
        ),
        assistant_msg(
            MODEL,
            "Opened #415. Reviews here take a few hours, so I scheduled myself a look at 14:00.",
        ),
        user_msg(woken),
        assistant_msg(
            MODEL,
            "One approval, and a question on the jitter's upper bound: I answered with the numbers from the backoff test and pushed a comment on the constant. CI is running; I will look again in two hours.",
        ),
    ];
    let mut view = RunView::from_messages(
        run.clone(),
        "Retry jitter fix",
        "coder",
        MODEL,
        &messages,
    )
    .in_repo("heiko-agent")
    .with_origin(Origin::Fork {
        from: run_id(),
        turn: 2,
    });
    view.status = RunStatus::Running;
    view.context = ContextWindow {
        used: 28_400,
        window: Some(272_000),
        before: None,
    };
    view.plugins = vec![PluginStatus {
        name: "workspace".into(),
        state: "a commit per turn".into(),
        tone: Tone::Quiet,
    }];
    let _ = ws.apply(&HostUpdate::Run(Box::new(view)), 0);
    apply_luau_folds(ws, &run, luau_records_of(luau_names::SCHEDULE, &fixture));
    nav(ws, Route::Run(run));
}

fn shift_due(node: &mut Value, shift: i64) {
    match node {
        Value::Object(fields) => {
            if fields.get("piece").and_then(Value::as_str) == Some("due")
                && let Some(at) = fields.get("at").and_then(Value::as_i64)
            {
                fields.insert("at".into(), json!(at + shift));
            }
            fields.values_mut().for_each(|c| shift_due(c, shift));
        }
        Value::Array(items) => {
            items.iter_mut().for_each(|i| shift_due(i, shift))
        }
        _ => {}
    }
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
                parent: None,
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

fn open_todo(ws: &mut HeadlessWorkspace) {
    ensure_retry_after(ws);
    let run = run_id();
    if !has_tool_call(ws, &run, "call_todo_1") {
        ensure_empty_seeded(ws, &run, 1, 15_400, None);
        let calls = [
            (
                "call_todo_3",
                "todo_write",
                json!({
                    "items": [
                        { "text": "Find where the loop reads the header", "status": "done" },
                        { "text": "Pass the parsed header to the retry policy", "status": "doing" },
                        { "text": "Cap the wait at the policy's longest delay", "status": "todo" },
                        { "text": "Add tests against the fake server", "status": "todo" },
                    ]
                }),
                "4 items (1 done, 1 in progress)",
            ),
            (
                "call_todo_1",
                "issue_create",
                json!({ "title": "Log malformed headers once per run" }),
                "Created is-4974: Log malformed headers once per run",
            ),
            (
                "call_todo_2",
                "issue_propose",
                json!({ "id": "is-4974", "to": "blocked", "reason": "is-0cad" }),
                "Asked to move is-4974 to Blocked",
            ),
        ];
        for (call, tool, args, text) in calls {
            apply_tool_call(
                ws,
                &run,
                call,
                tool,
                args,
                heiko_agent::tool::ToolOutput::text(text.to_owned()),
                false,
            );
        }
        for plugin in [luau_names::ISSUES, luau_names::TODO] {
            let fixture = luau_fixture(plugin, "note");
            apply_luau_folds(ws, &run, luau_records_of(plugin, &fixture));
        }
    }
    nav(ws, Route::Run(run));
}

fn demo_workspace_runs(
    conflicted: bool,
) -> Vec<heiko_ui_state::project_workspace::ProjectWorkspaceRun> {
    use heiko_ui_state::project_workspace::{
        ProjectWorkspaceRun,
        WorkspaceRunStatus as S,
    };

    [
        (
            "retry-after",
            S::InProgress,
            !conflicted,
            &["heiko-agent"][..],
            conflicted,
        ),
        (
            "rotation-jitter",
            S::InProgress,
            false,
            &["heiko-agent"][..],
            conflicted,
        ),
        (
            "mutants-triage",
            S::InReview,
            false,
            &["heiko-agent", "heiko-plugins"][..],
            false,
        ),
    ]
    .into_iter()
    .map(|(id, status, running, repos, conf)| ProjectWorkspaceRun {
        run: rid(id),
        title: id.into(),
        status,
        running,
        excluded: false,
        touched_repos: repos.iter().map(|&r| r.into()).collect(),
        conflicted: conf,
    })
    .collect()
}

fn demo_workspace_combined_files()
-> Vec<heiko_ui_state::project_workspace::ProjectWorkspaceCombinedFile> {
    use heiko_ui_data::diff::ChangeKind as K;
    use heiko_ui_state::project_workspace::ProjectWorkspaceCombinedFile;

    [
        (
            "heiko-agent",
            "crates/heiko-ai/src/retry.rs",
            K::Modified,
            18,
            4,
            &["retry-after"][..],
        ),
        (
            "heiko-agent",
            "crates/heiko-ai/src/ws/io/driver.rs",
            K::Modified,
            11,
            3,
            &["rotation-jitter"][..],
        ),
        (
            "heiko-agent",
            "crates/heiko-ai/tests/retry_after.rs",
            K::Added,
            42,
            0,
            &["retry-after", "mutants-triage"][..],
        ),
        (
            "heiko-plugins",
            "plugins/heiko-checks/init.luau",
            K::Modified,
            9,
            2,
            &["mutants-triage"][..],
        ),
    ]
    .into_iter()
    .map(|(repo, path, kind, added, removed, runs)| {
        ProjectWorkspaceCombinedFile {
            repo: repo.into(),
            path: path.into(),
            kind,
            added,
            removed,
            touched_by: runs.iter().map(|&r| rid(r)).collect(),
        }
    })
    .collect()
}

fn parse_single_demo_diff(diff_text: &str) -> heiko_ui_data::diff::FileDiff {
    heiko_ui_data::diff::parse_files(diff_text)
        .into_iter()
        .next()
        .expect("demo unified diff parses into one FileDiff")
}

#[allow(dead_code)]
pub(crate) fn demo_retry_combined_diff() -> heiko_ui_data::diff::FileDiff {
    let mut diff = parse_single_demo_diff(
        "--- a/crates/heiko-ai/src/retry.rs\n\
         +++ b/crates/heiko-ai/src/retry.rs\n\
         @@ -24,6 +24,10 @@\n\
         \x20pub fn next_delay(&self, attempt: u32, retry_after: Option<Duration>) -> Duration {\n\
         -    let backoff = self.base.saturating_mul(2u32.saturating_pow(attempt.min(6)));\n\
         -    backoff.min(self.max_delay)\n\
         +    if let Some(wait) = retry_after {\n\
         +        return wait.min(self.max_delay);\n\
         +    }\n\
         +    let exp = self.base.saturating_mul(2u32.saturating_pow(attempt.min(6)));\n\
         +    self.with_jitter(exp.min(self.max_delay))\n\
         \x20}\n",
    );
    diff.added = 18;
    diff.removed = 4;
    diff
}

fn open_workspace_snapshot(
    ws: &mut HeadlessWorkspace,
    revision: u64,
    conflicted: bool,
    customize: impl FnOnce(
        &mut heiko_ui_state::project_workspace::ProjectWorkspaceSnapshot,
    ),
) {
    ensure_retry_after(ws);
    let project = heiko_ui_plugin::ProjectId::from("heiko-agent");
    ws.project = Some(project.clone());
    let mut snap =
        heiko_ui_state::project_workspace::ProjectWorkspaceSnapshot {
            project,
            revision,
            repo_names: vec!["heiko-agent".into(), "heiko-plugins".into()],
            runs: demo_workspace_runs(conflicted),
            combined_files: demo_workspace_combined_files(),
            ..Default::default()
        };
    customize(&mut snap);
    let _ = ws.apply(&HostUpdate::ProjectWorkspace(Box::new(snap)), 0);
    nav(ws, Route::Workspace);
}

fn open_workspace_clean(ws: &mut HeadlessWorkspace) {
    open_workspace_snapshot(ws, 4, false, |snap| {
        snap.origin_sync.up_to_date = true;
    });
}

fn open_workspace_dirty(ws: &mut HeadlessWorkspace, queued: bool) {
    use heiko_ui_data::diff::ChangeKind;
    use heiko_ui_state::project_workspace::{
        ProjectWorkspaceDirtyFile,
        QueuedWorkspaceRoute,
    };

    let diffs = [
        (
            "heiko-agent",
            "crates/heiko-ai/src/retry.rs",
            "--- a/crates/heiko-ai/src/retry.rs\n\
             +++ b/crates/heiko-ai/src/retry.rs\n\
             @@ -25,5 +25,7 @@\n\
             \x20    if let Some(wait) = retry_after {\n\
             -        return wait.min(self.max_delay);\n\
             +        let clamped = wait.max(self.min_delay).min(self.max_delay);\n\
             +        tracing::debug!(?clamped, \"honoring server retry-after\");\n\
             +        return clamped;\n\
             \x20    }\n",
        ),
        (
            "heiko-plugins",
            "plugins/heiko-checks/init.luau",
            "--- a/plugins/heiko-checks/init.luau\n\
             +++ b/plugins/heiko-checks/init.luau\n\
             @@ -12,4 +12,5 @@\n\
             \x20local function should_rerun(changed)\n\
             -    return #changed > 0\n\
             +    return #changed > 0 and not changed.docs_only\n\
             +        and changed.exit_code == nil\n\
             \x20end\n",
        ),
    ];
    let dirty_files: Vec<_> = diffs
        .into_iter()
        .map(|(repo, path, text)| {
            let diff = parse_single_demo_diff(text);
            ProjectWorkspaceDirtyFile {
                repo: repo.into(),
                path: path.into(),
                kind: ChangeKind::Modified,
                added: diff.added,
                removed: diff.removed,
                diff: Some(diff),
            }
        })
        .collect();
    let dirty_added = dirty_files.iter().map(|f| f.added).sum();
    let dirty_removed = dirty_files.iter().map(|f| f.removed).sum();
    open_workspace_snapshot(ws, if queued { 9 } else { 7 }, false, |snap| {
        snap.dirty_files = dirty_files;
        snap.dirty_added = dirty_added;
        snap.dirty_removed = dirty_removed;
        if queued {
            snap.queued_route = Some(QueuedWorkspaceRoute {
                target_run: rid("retry-after"),
                commit_title: "Clamp server retry-after to policy bounds"
                    .into(),
                file_count: 2,
            });
        }
    });
}

fn open_workspace_conflict(ws: &mut HeadlessWorkspace) {
    use heiko_ui_state::project_workspace::ProjectWorkspaceConflict;

    let conflict_diff = parse_single_demo_diff(
        "--- a/crates/heiko-ai/src/retry.rs\n\
         +++ b/crates/heiko-ai/src/retry.rs\n\
         @@ -24,7 +24,11 @@\n\
         \x20pub fn next_delay(&self, attempt: u32, retry_after: Option<Duration>) -> Duration {\n\
         -    let backoff = self.base.saturating_mul(2u32.saturating_pow(attempt.min(6)));\n\
         -    backoff.min(self.max_delay)\n\
         +    // retry-after: honor explicit server Retry-After header\n\
         +    if let Some(wait) = retry_after {\n\
         +        return wait.min(self.max_delay);\n\
         +    }\n\
         +    // rotation-jitter: decorrelated full-jitter ceiling\n\
         +    self.sample_decorrelated_jitter(attempt).min(self.max_delay)\n\
         \x20}\n",
    );
    open_workspace_snapshot(ws, 11, true, |snap| {
        snap.conflicts = vec![ProjectWorkspaceConflict {
            repo: "heiko-agent".into(),
            path: "crates/heiko-ai/src/retry.rs".into(),
            colliding_runs: vec![rid("retry-after"), rid("rotation-jitter")],
            resolution_state: Default::default(),
            diff: Some(conflict_diff),
        }];
        snap.origin_sync.behind_commits = 2;
        snap.origin_sync.un_rebased_runs = vec![rid("mutants-triage")];
    });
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
