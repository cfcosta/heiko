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
    // Every project's open runs (ADR 0080).
    ("active", |ws, _| {
        ensure_retry_after(ws);
        let _ = ws.navigate(Route::Active);
    }),
    ("workspace", |ws, _| open_workspace_clean(ws)),
    ("workspace-clean", |ws, _| open_workspace_clean(ws)),
    ("workspace-dirty", |ws, _| open_workspace_dirty(ws)),
    ("workspace-queued", |ws, _| open_workspace_queued(ws)),
    ("workspace-conflict", |ws, _| open_workspace_conflict(ws)),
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
        let main = run_id();
        let fork = fork_id();
        let _ = ws.apply(
            &HostUpdate::BranchCode {
                main: main.clone(),
                fork: fork.clone(),
                code: heiko_ui_state::view::CodeState::Ready(branch_code()),
            },
            0,
        );
        let _ = ws.navigate(Route::Compare { main, fork });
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
        .param("note", "0");
        let _ = ws.navigate(Route::Plugin {
            plugin: heiko_luau_plugins::NAME.into(),
            page: link.page,
            params: link.params,
        });
    }),
    ("memory-block", |ws, _| {
        let link = heiko_luau_plugins::ui::project_page_link(
            heiko_luau_plugins::names::MEMORY,
            "notes",
            "heiko-agent",
        )
        .param("note", "0-3");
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
        plugin_page(ws, heiko_mcp::NAME, "servers", "project");
    }),
    ("mcp-add", |ws, _| {
        plugin_page(ws, heiko_mcp::NAME, "servers", "project");
        ws.synced.ui_state.apply(&UiEvent {
            plugin: heiko_mcp::NAME.to_owned(),
            key: heiko_mcp::ui::page::editor_key(
                ws.project.as_ref().map(|project| project.0.as_str()),
            ),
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
        let shown =
            ws.synced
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
    ("outputs", |ws, _| outputs_at(ws, "outputs")),
    ("outputs-saved", |ws, _| outputs_at(ws, "saved")),
    ("outputs-page", |ws, _| {
        let link = heiko_luau_plugins::ui::project_page_link(
            heiko_luau_plugins::names::OUTPUTS,
            "outputs",
            "heiko-agent",
        );
        let _ = ws.navigate(Route::Plugin {
            plugin: heiko_luau_plugins::NAME.into(),
            page: link.page,
            params: link.params,
        });
    }),
    ("plan-first", |ws, _| plan_first_at(ws, "proposed")),
    ("plan-first-drafting", |ws, _| plan_first_at(ws, "drafting")),
    ("plan-first-editing", |ws, _| plan_first_at(ws, "editing")),
    ("plan-first-edited", |ws, _| plan_first_at(ws, "edited")),
    ("plan-first-approved", |ws, _| plan_first_at(ws, "approved")),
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
    ("issues-proposed", |ws, host| {
        host.landed();
        let catalog = host.catalog(crate::catalog());
        let _ = ws.apply(&HostUpdate::catalog(catalog), 0);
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
        chatgpt_at(
            ws,
            host,
            heiko_chatgpt::ui::SignIn::PlanDisabled { account },
        );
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
    // Additional README / board demo screens
    ("run-investigating", |ws, _| {
        let run = RunId(Arc::from(crate::host::INVESTIGATING_RUN));
        if !ws.synced.runs.iter().any(|r| r.id == run) {
            let mut view =
                RunView::new(run.clone(), "Audit the last day", "coder", MODEL)
                    .in_repo("heiko-agent")
                    .started("today 11:58");
            view.push_user(crate::host::INVESTIGATING_ASKED);
            view.status = RunStatus::Running;
            let _ = ws.apply(&HostUpdate::Run(Box::new(view)), 0);
        }
        let _ = ws.navigate(Route::Run(run));
    }),
    ("issue-pr", |ws, _| {
        let _ = ws.navigate(Route::issue("is-7a20"));
    }),
    ("issue-empty", |ws, _| {
        let _ = ws.navigate(Route::issue("is-ced7"));
    }),
    // An issue's edit form, open with no run (ADR 0079): the key the
    // issue page keeps it open by, under the plugin that keeps issues.
    ("issue-edit", |ws, _| {
        let _ = ws.navigate(Route::issue("is-3f2a"));
        ws.synced.ui_state.apply(&UiEvent {
            plugin: heiko_luau_plugins::NAME.to_owned(),
            key: "issue-edit.is-3f2a".to_owned(),
            value: Some(json!(true)),
        });
    }),
    ("land-queue", |ws, _| {
        ensure_retry_after(ws);
        seed_land_queue(ws);
        let _ = ws.navigate(Route::Run(run_id()));
    }),
    ("land-queued", |ws, _| {
        ensure_retry_after(ws);
        seed_land_queue(ws);
        let _ = ws.navigate(Route::Run(fork_id()));
    }),
    ("log", |ws, _| open_vcs_log(ws)),
    ("status", |ws, _| open_vcs_card(ws, STATUS_CALL, SHOW_FILE)),
    ("show", |ws, _| open_vcs_card(ws, SHOW_CALL, SHOW_FILE)),
    ("diff", |ws, _| open_vcs_card(ws, DIFF_CALL, DIFF_FILE)),
    ("commit", |ws, _| open_vcs_card(ws, COMMIT_CALL, DIFF_FILE)),
    ("push", |ws, _| {
        ensure_retry_after(ws);
        let _ = ws.navigate(Route::Run(run_id()));
    }),
    ("pushed", |ws, _| {
        ensure_retry_after(ws);
        let _ = ws.navigate(Route::Run(run_id()));
    }),
    ("uploads", |ws, _| open_uploads(ws)),
    ("scheduled", |ws, _| open_scheduled(ws, "scheduled")),
    ("scheduled-composing", |ws, _| {
        open_scheduled(ws, "composing")
    }),
    ("scheduled-rescheduling", |ws, _| {
        open_scheduled(ws, "rescheduling");
    }),
    ("codemode", |ws, _| open_codemode(ws)),
    ("envrc-consent", |ws, _| open_envrc_consent(ws)),
    ("skill", |ws, _| open_skill(ws, true)),
    ("skill-missing", |ws, _| open_skill(ws, false)),
    ("todo", |ws, _| open_todo(ws)),
    ("watcher", |ws, _| open_watcher(ws, "new")),
    ("watcher-open", |ws, _| open_watcher(ws, "learned")),
    ("watcher-known", |ws, _| open_watcher(ws, "knew")),
    ("note-open", |ws, _| {
        ensure_retry_after(ws);
        let _ = ws.navigate(Route::Run(run_id()));
        ws.synced.ui_state.apply(&UiEvent {
            plugin: heiko_luau_plugins::NAME.to_owned(),
            key: format!(
                "{}/note-n0.open",
                heiko_luau_plugins::names::REASONING
            ),
            value: Some(json!(true)),
        });
    }),
];

/// `retry-after` finished, with its heads at `agent` in heiko-agent, and
/// `pr` as its pull request set, on its Review & ship screen.
fn ship_at(ws: &mut HeadlessWorkspace, pr: Option<PullRequest>, agent: &str) {
    ensure_retry_after(ws);
    let run = run_id();
    // A screen shows its stage as set here, not a request an earlier
    // screen sent and no host answered.
    ws.ship = Default::default();
    if let Some(view) = ws.synced.runs.iter_mut().find(|v| v.id == run) {
        view.status = heiko_ui_state::view::RunStatus::Finished(
            heiko_agent::event::StopReason::Stop,
        );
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
    let _ = ws.navigate(Route::PullRequest(run));
}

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
    let already =
        ws.synced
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

/// The retry-after run planning first (heiko-plan, ADR 0085), as its
/// fixture `fixture` leaves it; with the editor open on the plan's text
/// when the fixture is editing.
fn plan_first_at(ws: &mut HeadlessWorkspace, fixture: &str) {
    ensure_retry_after(ws);
    let run = run_id();
    let records = crate::luau_fixture(heiko_luau_plugins::names::PLAN, fixture);
    if records["state"]["editing"] == json!(true) {
        let versions = records["state"]["plan"]["versions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let text = versions
            .last()
            .and_then(|v| v["text"].as_str())
            .unwrap_or_default();
        let _ = ws.set_plugin_draft(
            heiko_luau_plugins::NAME,
            heiko_ui_plugin::tree::draft_key("heiko-plan/heiko-plan-editor"),
            text.to_owned(),
            0,
        );
    }
    for body in
        crate::luau_records_of(heiko_luau_plugins::names::PLAN, &records)
    {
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

/// The run that handed over a latency report and a plot (heiko-outputs,
/// ADR 0084), as its fixture `fixture` leaves it: both waiting to be
/// saved (`outputs`), or the plot saved (`saved`).
fn outputs_at(ws: &mut HeadlessWorkspace, fixture: &str) {
    ensure_retry_after(ws);
    let run = run_id();
    let records =
        crate::luau_fixture(heiko_luau_plugins::names::OUTPUTS, fixture);
    for body in
        crate::luau_records_of(heiko_luau_plugins::names::OUTPUTS, &records)
    {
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
        // The Ready fixture shows two clones going into one new project.
        let catalog = &mut ws.synced.catalog;
        let additional = heiko_ui_plugin::RepoId("docbert".into());
        if let Some(project) = catalog
            .projects
            .iter_mut()
            .find(|project| project.id.as_str() == "heiko-agent")
        {
            project.name = "heiko".into();
            if !project.repos.contains(&additional) {
                project.repos.push(additional.clone());
            }
        }
        if let Some(repo) =
            catalog.repos.iter_mut().find(|repo| repo.id == additional)
        {
            repo.project = "heiko-agent".into();
        }
        catalog
            .projects
            .retain(|project| project.id.as_str() != "docbert");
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

fn github_step(
    ws: &mut HeadlessWorkspace,
    host: &DemoHost,
    state: github::State,
) {
    github_sign_in(ws, host, state);
    setup_at(ws, GITHUB_STEP);
}

/// Three requests made offline, the first refused twice.
fn outbox() -> Vec<heiko_ui_state::pairing::Waiting> {
    use heiko_ui_state::pairing::Waiting;
    vec![
        Waiting {
            id: 41,
            what: "Message “Cap the hint at max_delay too”".into(),
            run: Some(run_id()),
            sends: 2,
        },
        Waiting {
            id: 42,
            what: "Close the run".into(),
            run: Some(run_id()),
            sends: 0,
        },
        Waiting {
            id: 43,
            what: "New run “Retry jitter on 503”".into(),
            run: None,
            sends: 0,
        },
    ]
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
        approval_digest: matches!(&standing, Standing::Waiting { .. })
            .then(|| format!("fixture-{name}")),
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
        title_policy: None,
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
            usage: heiko_ai::message::Usage {
                input: used,
                output: 420,
                total_tokens: used + 420,
                ..heiko_ai::message::Usage::default()
            },
        }),
        0,
    );
}

fn seed_land_queue(ws: &mut HeadlessWorkspace) {
    let fork = fork_id();
    let title = ws
        .synced
        .runs
        .iter()
        .find(|v| v.id == fork)
        .map_or_else(|| "Queue landings".to_owned(), |v| v.title.clone());
    let host_rs = "crates/heiko-ui/src/host.rs".to_owned();
    let queue = vec![
        heiko_ui_state::queue::Waiting {
            run: fork.0.to_string(),
            title,
            changes: 4,
            conflicts: Vec::new(),
            confirmed: Vec::new(),
            sub_agent: None,
        },
        heiko_ui_state::queue::Waiting {
            run: "load-agents".into(),
            title: "Load AGENTS.md".into(),
            changes: 2,
            conflicts: vec![host_rs.clone()],
            confirmed: vec![host_rs],
            sub_agent: None,
        },
    ];
    let _ = ws.apply(
        &HostUpdate::LandingQueue {
            main: run_id(),
            queue,
            conflicts: None,
        },
        0,
    );
}

fn open_vcs_log(ws: &mut HeadlessWorkspace) {
    ensure_retry_after(ws);
    let run = run_id();
    let empty = ws
        .synced
        .runs
        .iter()
        .find(|r| r.id == run)
        .is_some_and(|r| r.items.is_empty());
    if empty {
        seed_turn(ws, &run, 5, 81_000);
        let _ = ws.apply(
            &HostUpdate::Event(RunEvent::ToolStart {
                run: run.clone(),
                call_id: LOG_CALL.to_owned(),
                tool: "vcs_log".into(),
                args: json!({}),
                parent: None,
            }),
            0,
        );
        let _ = ws.apply(
            &HostUpdate::Event(RunEvent::ToolEnd {
                run: run.clone(),
                call_id: LOG_CALL.to_owned(),
                output: Arc::new(crate::change_log()),
                is_error: false,
                parent: None,
            }),
            0,
        );
    }
    ws.synced.ui_state.apply(&UiEvent {
        plugin: heiko_vcs::ui::NAME.to_owned(),
        key: heiko_vcs::ui::pick_key(&run, LOG_CALL),
        value: Some(json!(LOG_PICKED)),
    });
    let _ = ws.navigate(Route::Run(run));
}

fn open_vcs_card(ws: &mut HeadlessWorkspace, call: &str, file: &str) {
    ensure_retry_after(ws);
    let run = run_id();
    ws.synced.ui_state.apply(&UiEvent {
        plugin: heiko_vcs::ui::NAME.to_owned(),
        key: heiko_ui_plugin::tree::open_key(&heiko_vcs::ui::file_id(
            &run, call, file,
        )),
        value: Some(json!(true)),
    });
    let _ = ws.navigate(Route::Run(run));
}

fn open_uploads(ws: &mut HeadlessWorkspace) {
    ensure_retry_after(ws);
    let run = run_id();
    let turn_zero = ws
        .synced
        .runs
        .iter()
        .find(|r| r.id == run)
        .is_some_and(|r| r.turn == 0);
    if turn_zero {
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
    let _ = ws.navigate(Route::Run(run));
}

/// The chat that schedules its own follow-ups (heiko-schedule), as its
/// fixture `name` leaves it: `scheduled`, the person's form open
/// (`composing`), or one of its follow-ups being moved (`rescheduling`).
fn open_scheduled(ws: &mut HeadlessWorkspace, name: &str) {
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

    let run = RunId("scheduled-review".into());
    let mut fixture =
        crate::luau_fixture(heiko_luau_plugins::names::SCHEDULE, name);
    let shift =
        heiko_agents::shown::now() - fixture["now"].as_i64().unwrap_or(0);
    for wake in fixture["state"]["waiting"]
        .as_array_mut()
        .into_iter()
        .flatten()
    {
        for field in ["at", "made"] {
            let at = wake[field].as_i64().unwrap_or(0);
            wake[field] = json!(at + shift);
        }
    }
    shift_due(&mut fixture["view"], shift * 1000);
    let woken = fixture["state"]["cards"]
        .as_object()
        .and_then(|cards| cards.keys().next().cloned())
        .unwrap_or_default();

    let text = |body: &str| {
        Message::Assistant(AssistantMessage {
            content: vec![AssistantBlock::Text(TextContent {
                text: body.into(),
                text_signature: None,
            })],
            model: MODEL.into(),
            response_id: None,
            usage: Usage::default(),
            stop_reason: AiStop::Stop,
            error_message: None,
            timestamp: 0,
        })
    };
    let user = |body: String| {
        Message::User(UserMessage {
            content: UserContent::Text(body),
            timestamp: 0,
        })
    };
    let messages = [
        user(
            "Open a PR for the retry jitter fix and keep an eye on its \
             review."
                .into(),
        ),
        text(
            "Opened #415. Reviews here take a few hours, so I scheduled \
             myself a look at 14:00.",
        ),
        user(woken),
        text(
            "One approval, and a question on the jitter's upper bound: I \
             answered with the numbers from the backoff test and pushed a \
             comment on the constant. CI is running; I will look again in \
             two hours.",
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
    for record in [
        heiko_luau_plugins::Record::State {
            plugin: heiko_luau_plugins::names::SCHEDULE.into(),
            state: fixture["state"].take(),
        },
        heiko_luau_plugins::Record::View {
            plugin: heiko_luau_plugins::names::SCHEDULE.into(),
            view: fixture["view"].take(),
        },
    ] {
        let _ = ws.apply(
            &HostUpdate::PluginFold {
                run: run.clone(),
                plugin: heiko_luau_plugins::NAME.into(),
                body: serde_json::to_value(record).expect("plain JSON"),
            },
            0,
        );
    }
    let _ = ws.navigate(Route::Run(run));
}

fn shift_due(node: &mut serde_json::Value, shift: i64) {
    match node {
        serde_json::Value::Object(fields) => {
            if fields.get("piece").and_then(|p| p.as_str()) == Some("due")
                && let Some(at) = fields.get("at").and_then(|a| a.as_i64())
            {
                fields.insert("at".into(), json!(at + shift));
            }
            for child in fields.values_mut() {
                shift_due(child, shift);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                shift_due(item, shift);
            }
        }
        _ => {}
    }
}

fn has_tool_call(ws: &HeadlessWorkspace, run: &RunId, call_id: &str) -> bool {
    ws.synced
        .runs
        .iter()
        .find(|r| &r.id == run)
        .is_some_and(|r| {
            r.items.iter().any(|item| {
                matches!(item, heiko_ui_state::view::Item::Tool(card) if card.call_id == call_id)
            })
        })
}

fn open_codemode(ws: &mut HeadlessWorkspace) {
    use heiko_codemode::result::digest;

    struct Made {
        tool: &'static str,
        args: serde_json::Value,
        text: String,
        details: Option<serde_json::Value>,
        value: serde_json::Value,
    }

    ensure_retry_after(ws);
    let run = run_id();
    let call = "call_codemode";
    if has_tool_call(ws, &run, call) {
        ws.synced.ui_state.apply(&UiEvent {
            plugin: heiko_codemode::PLUGIN.to_owned(),
            key: heiko_ui_plugin::tree::open_key(
                &heiko_codemode::ui::calls_key(call),
            ),
            value: Some(json!(true)),
        });
        let _ = ws.navigate(Route::Run(run));
        return;
    }
    let empty = ws
        .synced
        .runs
        .iter()
        .find(|r| r.id == run)
        .is_some_and(|r| r.items.is_empty());
    if empty {
        let _ = ws.apply(
            &HostUpdate::Event(RunEvent::Steered {
                run: run.clone(),
                text: "Check the workspace layout, README, and current jj \
                       status before touching the retry policy."
                    .into(),
                request: None,
            }),
            0,
        );
        seed_turn(ws, &run, 1, 16_800);
    }
    let read = |path: &'static str, text: &str| {
        let count = text.lines().count();
        let details = json!({
            "kind": "text",
            "complete": true,
            "offset": 1,
            "returned_lines": count,
            "total_lines": count,
        });
        let mut value = details.clone();
        value["path"] = json!(path);
        value["text"] = json!(text);
        Made {
            tool: "read",
            args: json!({ "path": path }),
            text: text.to_owned(),
            details: Some(details),
            value,
        }
    };
    let grep = |pattern: &'static str, path: &'static str, text: &str| Made {
        tool: "grep",
        args: json!({ "pattern": pattern, "path": path }),
        text: text.to_owned(),
        details: None,
        value: json!(text),
    };
    let entries = json!([
        { "name": "architecture.md", "kind": "file", "size": 6_140 },
        { "name": "decisions", "kind": "dir", "items": 75 },
        { "name": "reference", "kind": "dir", "items": 12 },
    ]);
    let change = |id: &str, commit: &str, wc: bool| {
        json!({
            "change_id": id,
            "commit_id": commit,
            "description": "",
            "empty": wc,
            "conflict": false,
            "immutable": !wc,
            "working_copy": wc,
            "divergent": false,
            "bookmarks": if wc { json!([]) } else { json!(["main"]) },
        })
    };
    let status = json!({
        "working_copy": change(
            "qystttnmlrkzqyqvvkvyxqkmnlpwnwoy",
            "1b7a0c3d9e2f4a6b8c0d1e2f3a4b5c6d7e8f9a0b",
            true,
        ),
        "parents": [change(
            "wnszvrqpkkwkvqttmlnrmzxsqvoyspum",
            "9c41d2e7f0a35b6c8d9e0f1a2b3c4d5e6f7a8b9c",
            false,
        )],
        "changes": [],
        "conflicts": [],
        "too_large": [],
        "diff": "",
        "truncated": false,
    });
    let first = vec![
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
        Made {
            tool: "ls",
            args: json!({ "path": "docs" }),
            text: "architecture.md\ndecisions/\nreference/".into(),
            details: Some(json!({
                "dir": "/home/me/heiko-agent/docs",
                "entries": entries,
                "truncated": false,
            })),
            value: json!({ "entries": entries, "path": "docs" }),
        },
        Made {
            tool: "vcs_status",
            args: json!({}),
            text: "The working copy has no changes.".into(),
            details: Some(status.clone()),
            value: status,
        },
    ];
    let second = vec![
        grep(
            "retry_after",
            "crates/heiko-ai/src",
            "crates/heiko-ai/src/client.rs:88:     let hint = \
             retry_after(&response);\n\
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
    ];
    let emit_script = |ws: &mut HeadlessWorkspace,
                       call_id: &str,
                       code: &str,
                       made: &[Made],
                       wall_ms: u64| {
        let _ = ws.apply(
            &HostUpdate::Event(RunEvent::ToolStart {
                run: run.clone(),
                call_id: call_id.to_owned(),
                tool: heiko_codemode::description::NAME.into(),
                args: json!({ "code": code }),
                parent: None,
            }),
            0,
        );
        let rows: Vec<serde_json::Value> = made
            .iter()
            .enumerate()
            .map(|(n, m)| {
                json!({
                    "id": format!("{call_id}/{}", n + 1),
                    "name": m.tool,
                    "args": m.args.to_string(),
                    "status": "ok",
                    "ms": 8,
                    "error": null,
                    "cost": null,
                    "usage_uncertain": false,
                    "result": {
                        "text": m.text,
                        "details": m.details,
                        "value": digest(&m.value),
                    },
                })
            })
            .collect();
        let output: Vec<serde_json::Value> = made
            .iter()
            .map(|m| match &m.value {
                serde_json::Value::String(text) => {
                    json!({ "kind": "text", "text": text })
                }
                val => json!({ "kind": "json", "value": val }),
            })
            .collect();
        let mut result = heiko_agent::tool::ToolOutput::text(
            "Script completed\nWall time 0.04 seconds\nOutput:\n",
        );
        result.details = Some(json!({
            "calls": rows,
            "complete": true,
            "output": output,
            "store": null,
            "usage": heiko_ai::message::Usage::default(),
            "wall_ms": wall_ms,
        }));
        let _ = ws.apply(
            &HostUpdate::Event(RunEvent::ToolEnd {
                run: run.clone(),
                call_id: call_id.to_owned(),
                output: Arc::new(result),
                is_error: false,
                parent: None,
            }),
            0,
        );
    };
    emit_script(
        ws,
        call,
        "text(tools.read({path='README.md'}))\n\
         text(tools.read({path='Cargo.toml'}))\n\
         text(tools.ls({path='docs'}))\ntext(tools.vcs_status({}))",
        &first,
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
    emit_script(
        ws,
        "call_codemode_2",
        "for _, p in {'retry_after', 'Retry-After', 'RetryPolicy'} do\n\
         \ttext(tools.grep({pattern=p, path='crates/heiko-ai/src'}))\nend",
        &second,
        52,
    );
    ws.synced.ui_state.apply(&UiEvent {
        plugin: heiko_codemode::PLUGIN.to_owned(),
        key: heiko_ui_plugin::tree::open_key(&heiko_codemode::ui::calls_key(
            call,
        )),
        value: Some(json!(true)),
    });
    let _ = ws.navigate(Route::Run(run));
}

fn open_envrc_consent(ws: &mut HeadlessWorkspace) {
    ensure_retry_after(ws);
    let run = run_id();
    let record = heiko_direnv::Record::Asked {
        repo: "heiko-agent".into(),
        envrc: "watch_file flake.nix flake.lock nix/*.nix\n\
                watch_file rust-toolchain.toml\n\nuse flake\n"
            .into(),
    };
    let _ = ws.apply(
        &HostUpdate::PluginFold {
            run: run.clone(),
            plugin: heiko_direnv::NAME.into(),
            body: serde_json::to_value(record).expect("direnv record JSON"),
        },
        0,
    );
    let _ = ws.navigate(Route::Run(run));
}

fn open_skill(ws: &mut HeadlessWorkspace, found: bool) {
    ensure_retry_after(ws);
    let run = run_id();
    let call = if found {
        "call_skill"
    } else {
        "call_skill_missing"
    }
    .to_owned();
    if has_tool_call(ws, &run, &call) {
        let _ = ws.navigate(Route::Run(run));
        return;
    }
    let name = if found {
        "release-notes"
    } else {
        "deploy-prod"
    };
    let empty = ws
        .synced
        .runs
        .iter()
        .find(|r| r.id == run)
        .is_some_and(|r| r.items.is_empty());
    if empty {
        let _ = ws.apply(
            &HostUpdate::Event(RunEvent::Steered {
                run: run.clone(),
                text:
                    "Draft the v0.4 release notes from the commits since v0.3."
                        .into(),
                request: None,
            }),
            0,
        );
        seed_turn(ws, &run, 1, 14_200);
    }
    let _ = ws.apply(
        &HostUpdate::Event(RunEvent::ToolStart {
            run: run.clone(),
            call_id: call.clone(),
            tool: "skill".into(),
            args: json!({ "name": name }),
            parent: None,
        }),
        0,
    );
    let fixture =
        crate::luau_fixture(heiko_luau_plugins::names::SKILLS, "skill");
    let text = if found {
        fixture["text"].as_str().unwrap_or_default().to_owned()
    } else {
        "There is no skill \"deploy-prod\". The skills are: code-review, \
         release-notes."
            .to_owned()
    };
    let details = found.then(|| {
        json!({
            "plugin": heiko_luau_plugins::names::SKILLS,
            "value": fixture["value"],
            "step": fixture["step"],
            "kind": "look",
        })
    });
    let _ = ws.apply(
        &HostUpdate::Event(RunEvent::ToolEnd {
            run: run.clone(),
            call_id: call,
            output: Arc::new(heiko_agent::tool::ToolOutput {
                details,
                ..heiko_agent::tool::ToolOutput::text(text)
            }),
            is_error: !found,
            parent: None,
        }),
        0,
    );
    let _ = ws.navigate(Route::Run(run));
}

fn open_todo(ws: &mut HeadlessWorkspace) {
    ensure_retry_after(ws);
    let run = run_id();
    if has_tool_call(ws, &run, "call_todo_1") {
        let _ = ws.navigate(Route::Run(run));
        return;
    }
    let empty = ws
        .synced
        .runs
        .iter()
        .find(|r| r.id == run)
        .is_some_and(|r| r.items.is_empty());
    if empty {
        seed_turn(ws, &run, 1, 15_400);
    }
    let calls = [
        (
            "issue_create",
            json!({ "title": "Log malformed headers once per run" }),
            "Created is-4974: Log malformed headers once per run",
        ),
        (
            "issue_propose",
            json!({
                "id": "is-4974",
                "to": "blocked",
                "reason": "is-0cad",
            }),
            "Asked to move is-4974 to Blocked",
        ),
        (
            "todo_write",
            json!({
                "items": [
                    {
                        "text": "Find where the loop reads the header",
                        "status": "done",
                    },
                    {
                        "text": "Pass the parsed header to the retry policy",
                        "status": "doing",
                    },
                    {
                        "text": "Cap the wait at the policy's longest delay",
                        "status": "todo",
                    },
                    {
                        "text": "Add tests against the fake server",
                        "status": "todo",
                    },
                ]
            }),
            "4 items (1 done, 1 in progress)",
        ),
    ];
    for n in [2, 0, 1] {
        let (tool, args, text) = calls[n].clone();
        let call = format!("call_todo_{}", n + 1);
        let _ = ws.apply(
            &HostUpdate::Event(RunEvent::ToolStart {
                run: run.clone(),
                call_id: call.clone(),
                tool: tool.into(),
                args,
                parent: None,
            }),
            0,
        );
        let _ = ws.apply(
            &HostUpdate::Event(RunEvent::ToolEnd {
                run: run.clone(),
                call_id: call,
                output: Arc::new(heiko_agent::tool::ToolOutput::text(
                    text.to_owned(),
                )),
                is_error: false,
                parent: None,
            }),
            0,
        );
    }
    for plugin in [
        heiko_luau_plugins::names::ISSUES,
        heiko_luau_plugins::names::TODO,
    ] {
        let fixture = crate::luau_fixture(plugin, "note");
        for body in crate::luau_records_of(plugin, &fixture) {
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
    let _ = ws.navigate(Route::Run(run));
}

fn open_watcher(ws: &mut HeadlessWorkspace, shown: &'static str) {
    ensure_retry_after(ws);
    let run = run_id();
    let fixture =
        crate::luau_fixture(heiko_luau_plugins::names::WATCHER, shown);
    let record = heiko_luau_plugins::Record::View {
        plugin: heiko_luau_plugins::names::WATCHER.into(),
        view: fixture["view"].clone(),
    };
    let _ = ws.apply(
        &HostUpdate::PluginFold {
            run: run.clone(),
            plugin: heiko_luau_plugins::NAME.into(),
            body: serde_json::to_value(record).expect("plain JSON"),
        },
        0,
    );
    let _ = ws.navigate(Route::Run(run));
}

fn demo_workspace_runs(
    conflicted: bool,
) -> Vec<heiko_ui_state::project_workspace::ProjectWorkspaceRun> {
    use heiko_ui_state::project_workspace::{
        ProjectWorkspaceRun,
        WorkspaceRunStatus,
    };

    vec![
        ProjectWorkspaceRun {
            run: RunId(Arc::from("retry-after")),
            title: "retry-after".into(),
            status: WorkspaceRunStatus::InProgress,
            running: !conflicted,
            excluded: false,
            touched_repos: vec!["heiko-agent".into()],
            conflicted,
        },
        ProjectWorkspaceRun {
            run: RunId(Arc::from("rotation-jitter")),
            title: "rotation-jitter".into(),
            status: WorkspaceRunStatus::InProgress,
            running: false,
            excluded: false,
            touched_repos: vec!["heiko-agent".into()],
            conflicted,
        },
        ProjectWorkspaceRun {
            run: RunId(Arc::from("mutants-triage")),
            title: "mutants-triage".into(),
            status: WorkspaceRunStatus::InReview,
            running: false,
            excluded: false,
            touched_repos: vec!["heiko-agent".into(), "heiko-plugins".into()],
            conflicted: false,
        },
    ]
}

fn demo_workspace_combined_files()
-> Vec<heiko_ui_state::project_workspace::ProjectWorkspaceCombinedFile> {
    use heiko_ui_data::diff::ChangeKind;
    use heiko_ui_state::project_workspace::ProjectWorkspaceCombinedFile;

    let retry = RunId(Arc::from("retry-after"));
    let jitter = RunId(Arc::from("rotation-jitter"));
    let mutants = RunId(Arc::from("mutants-triage"));

    vec![
        ProjectWorkspaceCombinedFile {
            repo: "heiko-agent".into(),
            path: "crates/heiko-ai/src/retry.rs".into(),
            kind: ChangeKind::Modified,
            added: 18,
            removed: 4,
            touched_by: vec![retry.clone()],
        },
        ProjectWorkspaceCombinedFile {
            repo: "heiko-agent".into(),
            path: "crates/heiko-ai/src/ws/io/driver.rs".into(),
            kind: ChangeKind::Modified,
            added: 11,
            removed: 3,
            touched_by: vec![jitter],
        },
        ProjectWorkspaceCombinedFile {
            repo: "heiko-agent".into(),
            path: "crates/heiko-ai/tests/retry_after.rs".into(),
            kind: ChangeKind::Added,
            added: 42,
            removed: 0,
            touched_by: vec![retry, mutants.clone()],
        },
        ProjectWorkspaceCombinedFile {
            repo: "heiko-plugins".into(),
            path: "plugins/heiko-checks/init.luau".into(),
            kind: ChangeKind::Modified,
            added: 9,
            removed: 2,
            touched_by: vec![mutants],
        },
    ]
}

fn parse_single_demo_diff(diff_text: &str) -> heiko_ui_data::diff::FileDiff {
    heiko_ui_data::diff::parse_files(diff_text)
        .into_iter()
        .next()
        .expect("demo unified diff parses into one FileDiff")
}

fn demo_retry_combined_diff() -> heiko_ui_data::diff::FileDiff {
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

fn open_workspace_clean(ws: &mut HeadlessWorkspace) {
    use heiko_ui_plugin::ProjectId;
    use heiko_ui_state::project_workspace::{
        ProjectWorkspaceIntent,
        ProjectWorkspaceSnapshot,
        WorkspaceOriginSync,
    };

    ensure_retry_after(ws);
    let project = ProjectId::from("heiko-agent");
    ws.project = Some(project.clone());
    let snap = ProjectWorkspaceSnapshot {
        project: project.clone(),
        revision: 4,
        repo_names: vec!["heiko-agent".into(), "heiko-plugins".into()],
        runs: demo_workspace_runs(false),
        combined_files: demo_workspace_combined_files(),
        origin_sync: WorkspaceOriginSync {
            up_to_date: true,
            behind_commits: 0,
            un_rebased_runs: Vec::new(),
            main_conflicted_runs: Vec::new(),
            fetch_errors: Vec::new(),
        },
        ..Default::default()
    };
    let _ = ws.apply(&HostUpdate::ProjectWorkspace(Box::new(snap)), 0);
    let _ = ws.navigate(Route::Workspace);
    let _ = ws.project_workspace_intent(
        project.clone(),
        ProjectWorkspaceIntent::SelectFile(Some((
            "heiko-agent".into(),
            "crates/heiko-ai/src/retry.rs".into(),
        ))),
    );
    let _ = ws.apply(
        &HostUpdate::ProjectWorkspaceFileDiff {
            project,
            repo: "heiko-agent".into(),
            path: "crates/heiko-ai/src/retry.rs".into(),
            diff_key: (String::new(), String::new()),
            diff: Some(demo_retry_combined_diff()),
            error: None,
        },
        0,
    );
}

fn demo_workspace_dirty_files() -> (
    Vec<heiko_ui_state::project_workspace::ProjectWorkspaceDirtyFile>,
    usize,
    usize,
) {
    use heiko_ui_data::diff::ChangeKind;
    use heiko_ui_state::project_workspace::ProjectWorkspaceDirtyFile;

    let retry_edit = parse_single_demo_diff(
        "--- a/crates/heiko-ai/src/retry.rs\n\
         +++ b/crates/heiko-ai/src/retry.rs\n\
         @@ -25,5 +25,7 @@\n\
         \x20    if let Some(wait) = retry_after {\n\
         -        return wait.min(self.max_delay);\n\
         +        let clamped = wait.max(self.min_delay).min(self.max_delay);\n\
         +        tracing::debug!(?clamped, \"honoring server retry-after\");\n\
         +        return clamped;\n\
         \x20    }\n",
    );
    let plugin_edit = parse_single_demo_diff(
        "--- a/plugins/heiko-checks/init.luau\n\
         +++ b/plugins/heiko-checks/init.luau\n\
         @@ -12,4 +12,5 @@\n\
         \x20local function should_rerun(changed)\n\
         -    return #changed > 0\n\
         +    return #changed > 0 and not changed.docs_only\n\
         +        and changed.exit_code == nil\n\
         \x20end\n",
    );

    let dirty_added = retry_edit.added + plugin_edit.added;
    let dirty_removed = retry_edit.removed + plugin_edit.removed;
    let files = vec![
        ProjectWorkspaceDirtyFile {
            repo: "heiko-agent".into(),
            path: "crates/heiko-ai/src/retry.rs".into(),
            kind: ChangeKind::Modified,
            added: retry_edit.added,
            removed: retry_edit.removed,
            diff: Some(retry_edit),
        },
        ProjectWorkspaceDirtyFile {
            repo: "heiko-plugins".into(),
            path: "plugins/heiko-checks/init.luau".into(),
            kind: ChangeKind::Modified,
            added: plugin_edit.added,
            removed: plugin_edit.removed,
            diff: Some(plugin_edit),
        },
    ];
    (files, dirty_added, dirty_removed)
}

fn open_workspace_dirty(ws: &mut HeadlessWorkspace) {
    use heiko_ui_plugin::ProjectId;
    use heiko_ui_state::project_workspace::{
        ProjectWorkspaceIntent,
        ProjectWorkspaceSnapshot,
    };

    ensure_retry_after(ws);
    let project = ProjectId::from("heiko-agent");
    ws.project = Some(project.clone());
    let (dirty_files, dirty_added, dirty_removed) =
        demo_workspace_dirty_files();

    let snap = ProjectWorkspaceSnapshot {
        project: project.clone(),
        revision: 7,
        repo_names: vec!["heiko-agent".into(), "heiko-plugins".into()],
        runs: demo_workspace_runs(false),
        dirty_files,
        dirty_added,
        dirty_removed,
        combined_files: demo_workspace_combined_files(),
        ..Default::default()
    };
    let _ = ws.apply(&HostUpdate::ProjectWorkspace(Box::new(snap)), 0);
    let _ = ws.navigate(Route::Workspace);
    let _ = ws.project_workspace_intent(
        project.clone(),
        ProjectWorkspaceIntent::PickTargetRun(RunId(Arc::from("retry-after"))),
    );
    let _ = ws.project_workspace_intent(
        project,
        ProjectWorkspaceIntent::EditCommitTitle(
            "Clamp server retry-after to policy bounds".into(),
        ),
    );
}

fn open_workspace_queued(ws: &mut HeadlessWorkspace) {
    use heiko_ui_plugin::ProjectId;
    use heiko_ui_state::project_workspace::{
        ProjectWorkspaceIntent,
        ProjectWorkspaceSnapshot,
        QueuedWorkspaceRoute,
    };

    ensure_retry_after(ws);
    let project = ProjectId::from("heiko-agent");
    ws.project = Some(project.clone());
    let (dirty_files, dirty_added, dirty_removed) =
        demo_workspace_dirty_files();

    let snap = ProjectWorkspaceSnapshot {
        project: project.clone(),
        revision: 9,
        repo_names: vec!["heiko-agent".into(), "heiko-plugins".into()],
        runs: demo_workspace_runs(false),
        dirty_files,
        dirty_added,
        dirty_removed,
        combined_files: demo_workspace_combined_files(),
        queued_route: Some(QueuedWorkspaceRoute {
            target_run: RunId(Arc::from("retry-after")),
            commit_title: "Clamp server retry-after to policy bounds".into(),
            file_count: 2,
        }),
        ..Default::default()
    };
    let _ = ws.apply(&HostUpdate::ProjectWorkspace(Box::new(snap)), 0);
    let _ = ws.navigate(Route::Workspace);
    let _ = ws.project_workspace_intent(
        project.clone(),
        ProjectWorkspaceIntent::PickTargetRun(RunId(Arc::from("retry-after"))),
    );
    let _ = ws.project_workspace_intent(
        project,
        ProjectWorkspaceIntent::EditCommitTitle(
            "Clamp server retry-after to policy bounds".into(),
        ),
    );
}

fn open_workspace_conflict(ws: &mut HeadlessWorkspace) {
    use heiko_ui_plugin::ProjectId;
    use heiko_ui_state::project_workspace::{
        ProjectWorkspaceConflict,
        ProjectWorkspaceSnapshot,
        WorkspaceOriginSync,
    };

    ensure_retry_after(ws);
    let project = ProjectId::from("heiko-agent");
    ws.project = Some(project.clone());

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

    let snap = ProjectWorkspaceSnapshot {
        project,
        revision: 11,
        repo_names: vec!["heiko-agent".into(), "heiko-plugins".into()],
        runs: demo_workspace_runs(true),
        conflicts: vec![ProjectWorkspaceConflict {
            repo: "heiko-agent".into(),
            path: "crates/heiko-ai/src/retry.rs".into(),
            colliding_runs: vec![
                RunId(Arc::from("retry-after")),
                RunId(Arc::from("rotation-jitter")),
            ],
            resolution_state: Default::default(),
            diff: Some(conflict_diff),
        }],
        combined_files: demo_workspace_combined_files(),
        origin_sync: WorkspaceOriginSync {
            up_to_date: false,
            behind_commits: 2,
            un_rebased_runs: vec![RunId(Arc::from("mutants-triage"))],
            main_conflicted_runs: Vec::new(),
            fetch_errors: Vec::new(),
        },
        ..Default::default()
    };
    let _ = ws.apply(&HostUpdate::ProjectWorkspace(Box::new(snap)), 0);
    let _ = ws.navigate(Route::Workspace);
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
