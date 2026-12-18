//! Direct-bridge dispatch handler for the remaining shell-side `heiko-agents`
//! screens (`agents_overview`, `agents_notices`, `agent_panel`, `agent_wakes`).
//!
//! Validates every incoming payload cleanly against live [`RuneShellState`]
//! without `BoundSlice` tickets or `admits()`.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    ProjectId,
    tree::draft_key,
    wire_dto::agents::{PLUGIN as AGENTS_PLUGIN, StatusData},
};
use heiko_ui_state::route::Route;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    RuneShellState,
    ShellAction,
    shell::luau_root::{
        canonical_digest as digest,
        plugin_helpers as ph,
        ui_state::agents as st,
    },
};

const AGENTS_NEW_PAGE: &str = "new-agent";
const MAX_ANSWER_BYTES: usize = 4096;
const PENDING_REQ_PREFIX: &str = "pending_req:";

fn emit_tracked_act<R: Serialize, S: Serialize>(
    state: &mut RuneShellState,
    plugin: &'static str,
    namespace: &'static str,
    pending_req: &R,
    state_key: String,
    build_state: impl FnOnce(String) -> S,
    action: Value,
) {
    let request = Uuid::new_v4().to_string();
    ph::local_ui_set(
        state,
        namespace,
        format!("{PENDING_REQ_PREFIX}{request}"),
        pending_req,
    );
    ph::local_ui_set(
        state,
        namespace,
        state_key,
        &build_state(request.clone()),
    );
    ph::emit_plugin_act_with_request(state, plugin, action, Some(request));
}

fn nav_plugin(
    state: &mut RuneShellState,
    plugin: &str,
    page: &str,
    params: BTreeMap<String, String>,
) {
    state.navigate_workspace(Route::Plugin {
        plugin: plugin.to_owned(),
        page: page.to_owned(),
        params,
    });
}

/// Attempts to handle a direct Luau dispatch payload for the Agents domain.
/// Applies an Agents domain command against live shell state.
pub(super) fn apply(
    state: &mut RuneShellState,
    command: heiko_ui_client::bridge::AgentsCommand,
) {
    use heiko_ui_client::bridge::AgentsCommand as C;
    match command {
        // 1. agents_overview
        C::AgentsOverviewOpenChat { id } => {
            if let Some((_, Some(pid), Some(chat), _)) =
                find_overview_agent(state, &id)
            {
                let project = ProjectId::from(pid.as_str());
                let run_id = RunId(chat.into());
                state.update_workspace(|ws| {
                    ws.project = Some(project.clone());
                    ws.switcher_open = false;
                    ws.open_projects.insert(project);
                    ((), ws.navigate(Route::Run(run_id)))
                });
            }
        }
        C::AgentsOverviewOpenProject { id } => {
            if let Some((_, Some(pid), _, _)) = find_overview_agent(state, &id)
            {
                state.select_workspace_project(&ProjectId::from(pid.as_str()));
            }
        }
        C::AgentsOverviewNewAgent => {
            if state.with_workspace(st::is_overview_route) {
                nav_plugin(
                    state,
                    AGENTS_PLUGIN,
                    AGENTS_NEW_PAGE,
                    BTreeMap::new(),
                );
            }
        }
        C::AgentsOverviewAllowMore { id } => {
            if let Some((agent, _, _, true)) = find_overview_agent(state, &id) {
                ph::emit_plugin_act(
                    state,
                    AGENTS_PLUGIN,
                    json!({ "act": "allow_more", "agent": agent }),
                );
            }
        }

        // 2. agents_notices
        C::AgentsNoticesSetDraft {
            agent,
            notice_id,
            text,
        } => {
            if text.len() <= MAX_ANSWER_BYTES {
                let ik = st::answer_input_id(&agent, &notice_id);
                let dk = draft_key(&ik);
                ph::plugin_input_set(state, ik, text.clone(), false);
                ph::local_ui_set_raw(
                    state,
                    AGENTS_PLUGIN,
                    dk,
                    Value::String(text),
                );
            }
        }
        C::AgentsNoticesAnswer {
            agent,
            notice_id,
            answer,
        } => {
            apply_notice_act(state, &agent, &notice_id, Some(&answer));
        }
        C::AgentsNoticesDismiss { agent, notice_id } => {
            apply_notice_act(state, &agent, &notice_id, None);
        }

        // 3. agent_panel
        C::AgentPanelOpenDetails => {
            if state
                .with_workspace(|ws| st::live_panel_run_and_agent(ws).is_some())
                && !state.inspector_visible()
            {
                state.apply(ShellAction::ToggleInspector);
            }
        }
        C::AgentPanelPause { agent } => {
            apply_agent_panel_act(state, &agent, "pause");
        }
        C::AgentPanelResume { agent } => {
            apply_agent_panel_act(state, &agent, "resume");
        }
        C::AgentPanelAllowMore { agent } => {
            apply_agent_panel_act(state, &agent, "allow_more");
        }

        // 4. agent_wakes
        C::AgentWakesOpenFull { project_id } => {
            apply_wakes_open_full(state, &project_id);
        }
        C::AgentWakesBack => {
            let live = state.with_workspace(|ws| {
                let (placement, agent, _) =
                    st::wakes_active_placement(ws, &ph::read_overview(ws)?)?;
                (placement == "full_page" && ws.can_go_back()).then_some(agent)
            });
            if let Some(agent) = live {
                clear_wake_confirm(state, &agent);
                state.update_workspace(|ws| ((), ws.go_back()));
            }
        }
        C::AgentWakesRequestUnschedule { agent, name } => {
            if let Some(revision) = live_wake_row_revision(state, &agent, &name)
            {
                ph::local_ui_set(
                    state,
                    st::WAKES_UI_NAMESPACE,
                    st::wake_confirm_key(&agent),
                    &st::WakeConfirmState {
                        agent,
                        name,
                        revision,
                    },
                );
            }
        }
        C::AgentWakesCancelConfirm => {
            let agent = state.with_workspace(|ws| {
                st::wakes_active_placement(ws, &ph::read_overview(ws)?)
                    .map(|(_, a, _)| a)
            });
            if let Some(agent) = agent {
                clear_wake_confirm(state, &agent);
            }
        }
        C::AgentWakesConfirmUnschedule { agent, name } => {
            apply_wakes_confirm_unschedule(state, &agent, &name);
        }
    }
}

// ---------------------------------------------------------------------------
// 1. agents_overview
// ---------------------------------------------------------------------------

fn find_overview_agent(
    state: &RuneShellState,
    id: &str,
) -> Option<(String, Option<String>, Option<String>, bool)> {
    state.with_workspace(|ws| {
        ph::read_overview(ws)?.agents.iter().find_map(|agent| {
            if agent.name.trim().is_empty() {
                return None;
            }
            let pid = ph::find_agent_project(ws, &agent.name);
            (digest((pid.as_deref(), agent.name.as_str())) == id).then(|| {
                let chat = st::live_chat_run(
                    ws,
                    pid.as_deref(),
                    agent.chat.as_deref(),
                );
                (
                    agent.name.clone(),
                    pid,
                    chat,
                    matches!(agent.status, StatusData::AtCap),
                )
            })
        })
    })
}

// ---------------------------------------------------------------------------
// 2. agents_notices
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct PendingNotice {
    agent: String,
    notice_id: String,
    submitted_draft: Option<String>,
}

fn find_live_notice_choices(
    state: &RuneShellState,
    agent: &str,
    notice_id: &str,
) -> Option<Option<Vec<String>>> {
    let local: st::NoticeLocalState = ph::local_ui_get_or_default(
        state,
        st::NOTICE_UI_NAMESPACE,
        &st::notice_state_key(agent, notice_id),
    );
    if local.pending_request.is_some() {
        return None;
    }
    state.with_workspace(|ws| {
        let overview = ph::read_overview(ws)?;
        let (_, filter) = st::notice_surface_and_filter(ws, &overview)?;
        if filter.as_deref().is_some_and(|f| f != agent) {
            return None;
        }
        let found = overview.agents.iter().find(|a| a.name == agent)?;
        Some(
            found
                .notices
                .iter()
                .find(|n| n.id == notice_id)?
                .choices
                .clone(),
        )
    })
}

fn apply_notice_act(
    state: &mut RuneShellState,
    agent: &str,
    notice_id: &str,
    answer: Option<&str>,
) {
    let Some(live_choices) = find_live_notice_choices(state, agent, notice_id)
    else {
        return;
    };
    let (submitted_draft, action) = match (answer, live_choices) {
        (None, None) => (
            None,
            json!({ "act": "dismiss", "agent": agent, "notice": notice_id }),
        ),
        (Some(ans), Some(choices)) if !choices.is_empty() => {
            if !choices.iter().any(|c| c == ans) {
                return;
            }
            (
                None,
                json!({ "act": "answer", "agent": agent, "notice": notice_id, "answer": ans }),
            )
        }
        (Some(ans), Some(_)) => {
            let trimmed = ans.trim();
            if trimmed.is_empty() || ans.len() > MAX_ANSWER_BYTES {
                return;
            }
            let ik = st::answer_input_id(agent, notice_id);
            let draft = state
                .plugin_inputs
                .get(&ik)
                .map(|e| e.text.clone())
                .or_else(|| {
                    ph::local_ui_get_raw(state, AGENTS_PLUGIN, &draft_key(&ik))
                        .and_then(|v| v.as_str().map(str::to_owned))
                })
                .unwrap_or_else(|| ans.to_owned());
            (
                Some(draft),
                json!({ "act": "answer", "agent": agent, "notice": notice_id, "answer": trimmed }),
            )
        }
        _ => return,
    };
    emit_tracked_act(
        state,
        AGENTS_PLUGIN,
        st::NOTICE_UI_NAMESPACE,
        &PendingNotice {
            agent: agent.to_owned(),
            notice_id: notice_id.to_owned(),
            submitted_draft,
        },
        st::notice_state_key(agent, notice_id),
        |request| st::NoticeLocalState {
            pending_request: Some(request),
            error: None,
        },
        action,
    );
}

// ---------------------------------------------------------------------------
// 3. agent_panel
// ---------------------------------------------------------------------------

fn apply_agent_panel_act(state: &mut RuneShellState, agent: &str, act: &str) {
    let allowed = state.with_workspace(|ws| {
        let (_, live) = st::live_panel_run_and_agent(ws)?;
        if live.name != agent {
            return None;
        }
        match act {
            "pause" => !matches!(live.status, StatusData::Paused),
            "resume" => matches!(live.status, StatusData::Paused),
            "allow_more" => matches!(live.status, StatusData::AtCap),
            _ => false,
        }
        .then_some(())
    });
    if allowed.is_some() {
        ph::emit_plugin_act(
            state,
            AGENTS_PLUGIN,
            json!({ "act": act, "agent": agent }),
        );
    }
}

// ---------------------------------------------------------------------------
// 4. agent_wakes
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct WakePendingUnschedule {
    agent: String,
    name: String,
}

fn clear_wake_confirm(state: &mut RuneShellState, agent: &str) {
    ph::local_ui_remove(
        state,
        st::WAKES_UI_NAMESPACE,
        &st::wake_confirm_key(agent),
    );
}

fn apply_wakes_open_full(state: &mut RuneShellState, project_id: &str) {
    let live = state.with_workspace(|ws| {
        st::wakes_active_placement(ws, &ph::read_overview(ws)?)
    });
    let Some(("inspector_preview", agent_name, live_pid)) = live else {
        return;
    };
    if live_pid.is_empty() || live_pid != project_id {
        return;
    }
    clear_wake_confirm(state, &agent_name);
    nav_plugin(
        state,
        AGENTS_PLUGIN,
        st::AGENTS_OVERVIEW_PAGE,
        BTreeMap::from([
            ("project".to_owned(), project_id.to_owned()),
            (st::SECTION_PARAM.to_owned(), st::WAKES_SECTION.to_owned()),
        ]),
    );
}

fn live_wake_row_revision(
    state: &RuneShellState,
    agent: &str,
    name: &str,
) -> Option<String> {
    if ph::local_ui_get::<st::WakePendingItemState>(
        state,
        st::WAKES_UI_NAMESPACE,
        &st::wake_pending_item_key(agent, name),
    )
    .is_some()
    {
        return None;
    }
    state.with_workspace(|ws| {
        let overview = ph::read_overview(ws)?;
        let (_, live_agent, _) = st::wakes_active_placement(ws, &overview)?;
        if live_agent != agent {
            return None;
        }
        let found = overview.agents.iter().find(|a| a.name == agent)?;
        let item = found.scheduled.iter().find(|s| s.name == name)?;
        Some(st::scheduled_row_revision(agent, item, false).3)
    })
}

fn apply_wakes_confirm_unschedule(
    state: &mut RuneShellState,
    agent: &str,
    name: &str,
) {
    let Some(live_rev) = live_wake_row_revision(state, agent, name) else {
        return;
    };
    let Some(confirm) = ph::local_ui_get::<st::WakeConfirmState>(
        state,
        st::WAKES_UI_NAMESPACE,
        &st::wake_confirm_key(agent),
    ) else {
        return;
    };
    clear_wake_confirm(state, agent);
    if confirm.agent != agent
        || confirm.name != name
        || confirm.revision != live_rev
    {
        return;
    }
    emit_tracked_act(
        state,
        AGENTS_PLUGIN,
        st::WAKES_UI_NAMESPACE,
        &WakePendingUnschedule {
            agent: agent.to_owned(),
            name: name.to_owned(),
        },
        st::wake_pending_item_key(agent, name),
        |pending_request| st::WakePendingItemState { pending_request },
        json!({ "act": "unschedule", "agent": agent, "name": name }),
    );
}

// ---------------------------------------------------------------------------
// Host completion callbacks & native slot helpers
// ---------------------------------------------------------------------------

fn take_pending_req<T: DeserializeOwned>(
    state: &mut RuneShellState,
    namespace: &'static str,
    request: &str,
) -> Option<T> {
    let key = format!("{PENDING_REQ_PREFIX}{request}");
    state
        .local_plugin_ui
        .get_mut(namespace)?
        .remove(&key)
        .and_then(|v| serde_json::from_value(v).ok())
}

pub(crate) fn finish_notice_action(
    state: &mut RuneShellState,
    plugin: &str,
    request: &str,
    error: Option<&str>,
) {
    if plugin != AGENTS_PLUGIN || request.is_empty() {
        return;
    }
    let Some(pending) = take_pending_req::<PendingNotice>(
        state,
        st::NOTICE_UI_NAMESPACE,
        request,
    ) else {
        return;
    };
    let state_key = st::notice_state_key(&pending.agent, &pending.notice_id);
    let current: st::NoticeLocalState =
        ph::local_ui_get_or_default(state, st::NOTICE_UI_NAMESPACE, &state_key);
    if current.pending_request.as_deref() != Some(request) {
        return;
    }

    match error {
        Some(message) => {
            ph::local_ui_set(
                state,
                st::NOTICE_UI_NAMESPACE,
                state_key,
                &st::NoticeLocalState {
                    pending_request: None,
                    error: Some(crate::shell::luau_root::display_capped(
                        message, 240,
                    )),
                },
            );
        }
        None => {
            ph::local_ui_remove(state, st::NOTICE_UI_NAMESPACE, &state_key);
            if let Some(submitted) = pending.submitted_draft {
                let live = state.with_workspace(|ws| {
                    st::read_notice_draft(
                        state,
                        ws,
                        &pending.agent,
                        &pending.notice_id,
                    )
                });
                if live == submitted {
                    let ik =
                        st::answer_input_id(&pending.agent, &pending.notice_id);
                    state.plugin_inputs.remove(&ik);
                    ph::local_ui_remove(state, AGENTS_PLUGIN, &draft_key(&ik));
                }
            }
        }
    }
}

pub(crate) fn finish_wake_action(
    state: &mut RuneShellState,
    plugin: &str,
    request: &str,
    _error: Option<&str>,
) {
    if plugin != AGENTS_PLUGIN || request.is_empty() {
        return;
    }
    let Some(pending) = take_pending_req::<WakePendingUnschedule>(
        state,
        st::WAKES_UI_NAMESPACE,
        request,
    ) else {
        return;
    };
    let item_key = st::wake_pending_item_key(&pending.agent, &pending.name);
    let current: Option<st::WakePendingItemState> =
        ph::local_ui_get(state, st::WAKES_UI_NAMESPACE, &item_key);
    if current.as_ref().map(|item| item.pending_request.as_str())
        == Some(request)
    {
        ph::local_ui_remove(state, st::WAKES_UI_NAMESPACE, &item_key);
    }
}
