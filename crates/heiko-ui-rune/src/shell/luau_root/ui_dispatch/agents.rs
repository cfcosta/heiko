//! Direct-bridge dispatch handler for the Agents, MCP, Direnv, and Plugin
//! Details screens.
//!
//! Validates every incoming payload cleanly against live [`RuneShellState`]
//! without `BoundSlice` tickets or `admits()`.

use std::collections::{BTreeMap, BTreeSet};

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    ENTRY,
    ProjectId,
    tree::draft_key,
    wire_dto::{
        agents::{
            PLUGIN as AGENTS_PLUGIN,
            StatusData,
            StoredSettings as AgentStoredSettings,
        },
        direnv::{DirenvProjectData, DirenvRecord, DirenvStoredSettings},
    },
};
use heiko_ui_state::{
    route::{PROJECT_PARAM, Route},
    workspace::WorkspaceEvent,
};
use rune::Tx;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    RuneShellState,
    ShellAction,
    shell::luau_root::{
        canonical_digest as digest,
        plugin_helpers::{
            catalog_plugin_data_raw,
            catalog_settings_in,
            catalog_settings_or_default,
            emit_plugin_act,
            emit_plugin_act_with_request,
            find_agent_project,
            local_ui_get,
            local_ui_get_or_default,
            local_ui_get_raw,
            local_ui_remove,
            local_ui_set,
            local_ui_set_raw,
            plugin_input_set,
            plugin_input_text,
            project_agent_name,
            read_overview,
        },
        ui_state::agents::{
            DIRENV_PLUGIN,
            DIRENV_UI_NAMESPACE,
            MCP_PLUGIN,
            McpCorrelationKey,
            McpEditorMode,
            McpPendingRemoval,
            McpPendingSave,
            McpSavePhase,
            McpScope,
            McpScopedEditorState,
            McpValidationState,
            NOTICE_UI_NAMESPACE,
            PLUGIN_DETAILS_EXPANDED_KEY,
            PLUGIN_DETAILS_UI_NAMESPACE,
            WAKES_UI_NAMESPACE,
            agent_settings_models,
            answer_input_id,
            direnv_live_asked_digests,
            envrc_content_digest,
            is_valid_entry_hash,
            live_chat_run,
            mcp_action_rows,
            mcp_editor_state_key,
            mcp_entry_input_key,
            mcp_name_input_key,
            mcp_removal_transient_key,
            mcp_route_project,
            mcp_scoped_plugin_data,
            notice_surface_and_filter,
            plugin_entry_id,
            read_direnv_run_record,
            scheduled_row_revision,
            standing_grown,
            valid_server_name,
            wakes_active_placement,
        },
    },
};

const AGENTS_OVERVIEW_PAGE: &str = "agents";
const AGENTS_NEW_PAGE: &str = "new-agent";
const AGENTS_SETTINGS_PAGE: &str = "settings";
const SECTION_PARAM: &str = "section";
const WAKES_SECTION: &str = "wakes";
const MAX_ANSWER_BYTES: usize = 4096;

const PENDING_REQ_PREFIX: &str = "pending_req:";
const NOTICE_STATE_PREFIX: &str = "notice_state:";
const CONFIRM_PREFIX: &str = "confirm:";
const PENDING_ITEM_PREFIX: &str = "pending_item:";

const LUAU_PLUGINS_MANAGER: &str = "heiko-luau-plugins";
const LUAU_PLUGINS_PAGE: &str = "luau-plugins";
const PACKAGE_ID_PARAM: &str = "package_id";
const MAX_EXPANDED_TESTS: usize = 256;

const MCP_SERVERS_PAGE: &str = "servers";
const MAX_ERROR_BYTES: usize = 240;

const DIRENV_SETTINGS_PAGE: &str = "settings";
const DIRENV_ACTIVE_REVIEW_KEY: &str = "active_review";
const DIRENV_DECIDED_PREFIX: &str = "decided:";

const EFFORTS: [&str; 3] = ["low", "medium", "high"];
const CAPS: [u64; 5] = [250_000, 500_000, 1_000_000, 2_000_000, 5_000_000];
const WINDOWS: [u64; 4] = [10, 30, 60, 300];

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum AgentsDispatchEvent {
    // 1. agents_overview
    AgentsOverviewOpenChat {
        id: String,
    },
    AgentsOverviewOpenProject {
        id: String,
    },
    AgentsOverviewNewAgent,
    AgentsOverviewAllowMore {
        id: String,
    },

    // 2. agents_notices
    AgentsNoticesSetDraft {
        agent: String,
        notice_id: String,
        text: String,
    },
    AgentsNoticesAnswer {
        agent: String,
        notice_id: String,
        answer: String,
    },
    AgentsNoticesDismiss {
        agent: String,
        notice_id: String,
    },

    // 3. agent_panel
    AgentPanelOpenDetails,
    AgentPanelPause {
        agent: String,
    },
    AgentPanelResume {
        agent: String,
    },
    AgentPanelAllowMore {
        agent: String,
    },

    // 4. agent_wakes
    AgentWakesOpenFull {
        project_id: String,
    },
    AgentWakesBack,
    AgentWakesRequestUnschedule {
        agent: String,
        name: String,
    },
    AgentWakesCancelConfirm,
    AgentWakesConfirmUnschedule {
        agent: String,
        name: String,
    },

    // 5. agent_settings
    AgentSettingsSelect {
        field: String,
        choice_id: String,
    },

    // 6. plugin_details
    PluginDetailsOpenPackage {
        id: String,
    },
    PluginDetailsBackToOverview,
    PluginDetailsToggleTest {
        id: String,
    },
    PluginDetailsSetEnabled {
        id: String,
        enabled: bool,
    },
    PluginDetailsForkBuiltIn {
        id: String,
    },
    PluginDetailsRevertBuiltIn {
        id: String,
    },
    PluginDetailsApprove {
        id: String,
    },
    PluginDetailsWritePlugin,

    // 7. mcp_editor
    McpEditorOpenAdd {
        scope: McpScope,
    },
    McpEditorOpenEdit {
        scope: McpScope,
        name: String,
    },
    McpEditorRequestSave {
        scope: McpScope,
        draft_version: u64,
    },
    McpEditorConfirmSave {
        scope: McpScope,
        request_token: String,
        draft_version: u64,
    },
    McpEditorRetrySave {
        scope: McpScope,
        draft_version: u64,
    },
    McpEditorCancel {
        scope: McpScope,
    },

    // 8. mcp_actions
    McpActionsArmRemove {
        server_id: String,
        scope: McpScope,
    },
    McpActionsCancelRemove {
        scope: McpScope,
    },
    McpActionsConfirmRemove {
        server_id: String,
        name: String,
        scope: McpScope,
        entry_hash: String,
    },
    McpActionsConnect {
        server_id: String,
        scope: McpScope,
    },
    McpActionsAuthorize {
        server_id: String,
        scope: McpScope,
    },
    McpActionsToggleEnable {
        server_id: String,
        scope: McpScope,
        enabled: bool,
    },

    // 9. mcp_contributions
    McpContributionsOpenServers {
        project: String,
    },
    McpContributionsApprovePending {
        project: String,
        server: String,
        hash: String,
    },
    McpContributionsDeferPending {
        project: String,
        server: String,
        hash: String,
    },
    McpContributionsReconnectServer {
        #[serde(default)]
        project: Option<String>,
        server: String,
    },
    McpContributionsSignInServer {
        #[serde(default)]
        project: Option<String>,
        server: String,
    },

    // 10. direnv_settings
    DirenvSettingsToggleRepo {
        project_id: String,
        repo_id: String,
        load: bool,
        content_digest: String,
    },

    // 11. direnv_contributions
    DirenvContributionsReload {
        run_id: String,
    },
    DirenvContributionsOpenReview {
        project_id: String,
        repo: String,
        content_digest: String,
    },
    DirenvContributionsToggleMenuRepo {
        project_id: String,
        repo: String,
        load: bool,
    },
}

/// Attempts to handle a direct Luau dispatch payload for the Agents, MCP,
/// Direnv, or Plugin Details domains. Returns `true` if the event belonged to
/// this domain.
pub(super) fn try_apply(
    state: &mut RuneShellState,
    _tx: Option<&mut Tx>,
    value: &Value,
) -> bool {
    let Ok(event) =
        serde_json::from_value::<AgentsDispatchEvent>(value.clone())
    else {
        return false;
    };

    match event {
        // 1. agents_overview
        AgentsDispatchEvent::AgentsOverviewOpenChat { id } => {
            apply_overview_open_chat(state, &id);
        }
        AgentsDispatchEvent::AgentsOverviewOpenProject { id } => {
            apply_overview_open_project(state, &id);
        }
        AgentsDispatchEvent::AgentsOverviewNewAgent => {
            apply_overview_new_agent(state);
        }
        AgentsDispatchEvent::AgentsOverviewAllowMore { id } => {
            apply_overview_allow_more(state, &id);
        }

        // 2. agents_notices
        AgentsDispatchEvent::AgentsNoticesSetDraft {
            agent,
            notice_id,
            text,
        } => {
            apply_notice_set_draft(state, &agent, &notice_id, text);
        }
        AgentsDispatchEvent::AgentsNoticesAnswer {
            agent,
            notice_id,
            answer,
        } => {
            apply_notice_answer(state, &agent, &notice_id, &answer);
        }
        AgentsDispatchEvent::AgentsNoticesDismiss { agent, notice_id } => {
            apply_notice_dismiss(state, &agent, &notice_id);
        }

        // 3. agent_panel
        AgentsDispatchEvent::AgentPanelOpenDetails => {
            apply_agent_panel_open_details(state);
        }
        AgentsDispatchEvent::AgentPanelPause { agent } => {
            apply_agent_panel_act(state, &agent, "pause");
        }
        AgentsDispatchEvent::AgentPanelResume { agent } => {
            apply_agent_panel_act(state, &agent, "resume");
        }
        AgentsDispatchEvent::AgentPanelAllowMore { agent } => {
            apply_agent_panel_act(state, &agent, "allow_more");
        }

        // 4. agent_wakes
        AgentsDispatchEvent::AgentWakesOpenFull { project_id } => {
            apply_wakes_open_full(state, &project_id);
        }
        AgentsDispatchEvent::AgentWakesBack => {
            apply_wakes_back(state);
        }
        AgentsDispatchEvent::AgentWakesRequestUnschedule { agent, name } => {
            apply_wakes_request_unschedule(state, &agent, &name);
        }
        AgentsDispatchEvent::AgentWakesCancelConfirm => {
            apply_wakes_cancel_confirm(state);
        }
        AgentsDispatchEvent::AgentWakesConfirmUnschedule { agent, name } => {
            apply_wakes_confirm_unschedule(state, &agent, &name);
        }

        // 5. agent_settings
        AgentsDispatchEvent::AgentSettingsSelect { field, choice_id } => {
            apply_agent_settings_select(state, &field, &choice_id);
        }

        // 6. plugin_details
        AgentsDispatchEvent::PluginDetailsOpenPackage { id } => {
            apply_plugin_details_open_package(state, &id);
        }
        AgentsDispatchEvent::PluginDetailsBackToOverview => {
            state.navigate_workspace(Route::Plugin {
                plugin: LUAU_PLUGINS_MANAGER.to_owned(),
                page: LUAU_PLUGINS_PAGE.to_owned(),
                params: BTreeMap::new(),
            });
        }
        AgentsDispatchEvent::PluginDetailsToggleTest { id } => {
            apply_plugin_details_toggle_test(state, &id);
        }
        AgentsDispatchEvent::PluginDetailsSetEnabled { id, enabled } => {
            apply_plugin_details_set_enabled(state, &id, enabled);
        }
        AgentsDispatchEvent::PluginDetailsForkBuiltIn { id } => {
            apply_plugin_details_builtin_act(state, &id, "fork_built_in");
        }
        AgentsDispatchEvent::PluginDetailsRevertBuiltIn { id } => {
            apply_plugin_details_builtin_act(state, &id, "revert_built_in");
        }
        AgentsDispatchEvent::PluginDetailsApprove { id } => {
            apply_plugin_details_approve(state, &id);
        }
        AgentsDispatchEvent::PluginDetailsWritePlugin => {
            state.put_plugin_composer_text("/plugin ".to_owned());
        }

        // 7. mcp_editor
        AgentsDispatchEvent::McpEditorOpenAdd { scope } => {
            apply_mcp_editor_open_add(state, &scope);
        }
        AgentsDispatchEvent::McpEditorOpenEdit { scope, name } => {
            apply_mcp_editor_open_edit(state, &scope, &name);
        }
        AgentsDispatchEvent::McpEditorRequestSave {
            scope,
            draft_version,
        } => {
            apply_mcp_editor_request_save(state, &scope, draft_version);
        }
        AgentsDispatchEvent::McpEditorConfirmSave {
            scope,
            request_token,
            draft_version,
        } => {
            apply_mcp_editor_confirm_save(
                state,
                &scope,
                &request_token,
                draft_version,
            );
        }
        AgentsDispatchEvent::McpEditorRetrySave {
            scope,
            draft_version,
        } => {
            apply_mcp_editor_retry_save(state, &scope, draft_version);
        }
        AgentsDispatchEvent::McpEditorCancel { scope } => {
            apply_mcp_editor_cancel(state, &scope);
        }

        // 8. mcp_actions
        AgentsDispatchEvent::McpActionsArmRemove { server_id, scope } => {
            apply_mcp_actions_arm_remove(state, &server_id, &scope);
        }
        AgentsDispatchEvent::McpActionsCancelRemove { scope } => {
            apply_mcp_actions_cancel_remove(state, &scope);
        }
        AgentsDispatchEvent::McpActionsConfirmRemove {
            server_id,
            name,
            scope,
            entry_hash,
        } => {
            apply_mcp_actions_confirm_remove(
                state,
                &server_id,
                &name,
                &scope,
                &entry_hash,
            );
        }
        AgentsDispatchEvent::McpActionsConnect { server_id, scope } => {
            apply_mcp_actions_connect(state, &server_id, &scope);
        }
        AgentsDispatchEvent::McpActionsAuthorize { server_id, scope } => {
            apply_mcp_actions_authorize(state, &server_id, &scope);
        }
        AgentsDispatchEvent::McpActionsToggleEnable {
            server_id,
            scope,
            enabled,
        } => {
            apply_mcp_actions_toggle_enable(state, &server_id, &scope, enabled);
        }

        // 9. mcp_contributions
        AgentsDispatchEvent::McpContributionsOpenServers { project } => {
            apply_mcp_contrib_open_servers(state, &project);
        }
        AgentsDispatchEvent::McpContributionsApprovePending {
            project,
            server,
            hash,
        } => {
            apply_mcp_contrib_pending(
                state, &project, &server, &hash, "approve",
            );
        }
        AgentsDispatchEvent::McpContributionsDeferPending {
            project,
            server,
            hash,
        } => {
            apply_mcp_contrib_pending(state, &project, &server, &hash, "later");
        }
        AgentsDispatchEvent::McpContributionsReconnectServer {
            project,
            server,
        } => {
            apply_mcp_contrib_server(state, project.as_deref(), &server, false);
        }
        AgentsDispatchEvent::McpContributionsSignInServer {
            project,
            server,
        } => {
            apply_mcp_contrib_server(state, project.as_deref(), &server, true);
        }

        // 10. direnv_settings
        AgentsDispatchEvent::DirenvSettingsToggleRepo {
            project_id,
            repo_id,
            load,
            content_digest,
        } => {
            apply_direnv_settings_toggle(
                state,
                &project_id,
                &repo_id,
                load,
                &content_digest,
            );
        }

        // 11. direnv_contributions
        AgentsDispatchEvent::DirenvContributionsReload { run_id } => {
            apply_direnv_contrib_reload(state, &run_id);
        }
        AgentsDispatchEvent::DirenvContributionsOpenReview {
            project_id,
            repo,
            content_digest,
        } => {
            apply_direnv_contrib_open_review(
                state,
                &project_id,
                &repo,
                &content_digest,
            );
        }
        AgentsDispatchEvent::DirenvContributionsToggleMenuRepo {
            project_id,
            repo,
            load,
        } => {
            apply_direnv_contrib_toggle_menu(state, &project_id, &repo, load);
        }
    }
    true
}

// ---------------------------------------------------------------------------
// 1. agents_overview handlers
// ---------------------------------------------------------------------------

fn find_overview_agent(
    state: &RuneShellState,
    id: &str,
) -> Option<(String, Option<String>, Option<String>, bool)> {
    state.with_workspace(|ws| {
        let overview = read_overview(ws)?;
        for agent in &overview.agents {
            if agent.name.trim().is_empty() {
                continue;
            }
            let project_id = find_agent_project(ws, &agent.name);
            let candidate_id =
                digest((project_id.as_deref(), agent.name.as_str()));
            if candidate_id == id {
                let chat_run_id = live_chat_run(
                    ws,
                    project_id.as_deref(),
                    agent.chat.as_deref(),
                );
                let can_allow_more = matches!(agent.status, StatusData::AtCap);
                return Some((
                    agent.name.clone(),
                    project_id,
                    chat_run_id,
                    can_allow_more,
                ));
            }
        }
        None
    })
}

fn apply_overview_open_chat(state: &mut RuneShellState, id: &str) {
    let Some((_, Some(project_id), Some(chat_run_id), _)) =
        find_overview_agent(state, id)
    else {
        return;
    };
    let project = ProjectId::from(project_id.as_str());
    let run_id = RunId(chat_run_id.into());
    state.update_workspace(|ws| {
        ws.project = Some(project.clone());
        ws.switcher_open = false;
        ws.open_projects.insert(project);
        let events = ws.navigate(Route::Run(run_id));
        ((), events)
    });
}

fn apply_overview_open_project(state: &mut RuneShellState, id: &str) {
    let Some((_, Some(project_id), _, _)) = find_overview_agent(state, id)
    else {
        return;
    };
    state.select_workspace_project(&ProjectId::from(project_id.as_str()));
}

fn apply_overview_new_agent(state: &mut RuneShellState) {
    let on_overview = state.with_workspace(|ws| {
        matches!(
            ws.route(),
            Route::Plugin { plugin, page, params }
                if plugin == AGENTS_PLUGIN
                    && page == AGENTS_OVERVIEW_PAGE
                    && !params.contains_key(SECTION_PARAM)
        )
    });
    if !on_overview {
        return;
    }
    state.navigate_workspace(Route::Plugin {
        plugin: AGENTS_PLUGIN.to_owned(),
        page: AGENTS_NEW_PAGE.to_owned(),
        params: Default::default(),
    });
}

fn apply_overview_allow_more(state: &mut RuneShellState, id: &str) {
    let Some((agent_name, _, _, true)) = find_overview_agent(state, id) else {
        return;
    };
    emit_plugin_act(
        state,
        AGENTS_PLUGIN,
        json!({ "act": "allow_more", "agent": agent_name }),
    );
}

// ---------------------------------------------------------------------------
// 2. agents_notices handlers
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct PendingNotice {
    agent: String,
    notice_id: String,
    submitted_draft: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct NoticeLocalState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_request: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn notice_state_key(agent: &str, notice_id: &str) -> String {
    format!("{NOTICE_STATE_PREFIX}{agent}\u{1f}{notice_id}")
}

fn dispatch_notice_action(
    state: &mut RuneShellState,
    agent: &str,
    notice_id: &str,
    submitted_draft: Option<String>,
    action: Value,
) {
    let request = Uuid::new_v4().to_string();
    let pending = PendingNotice {
        agent: agent.to_owned(),
        notice_id: notice_id.to_owned(),
        submitted_draft,
    };
    local_ui_set(
        state,
        NOTICE_UI_NAMESPACE,
        format!("{PENDING_REQ_PREFIX}{request}"),
        &pending,
    );
    local_ui_set(
        state,
        NOTICE_UI_NAMESPACE,
        notice_state_key(agent, notice_id),
        &NoticeLocalState {
            pending_request: Some(request.clone()),
            error: None,
        },
    );
    emit_plugin_act_with_request(state, AGENTS_PLUGIN, action, Some(request));
}

fn apply_notice_set_draft(
    state: &mut RuneShellState,
    agent: &str,
    notice_id: &str,
    text: String,
) {
    if text.len() > MAX_ANSWER_BYTES {
        return;
    }
    let input_key = answer_input_id(agent, notice_id);
    let dkey = draft_key(&input_key);
    plugin_input_set(state, input_key, text.clone(), false);
    local_ui_set_raw(state, AGENTS_PLUGIN, dkey, Value::String(text));
}

fn apply_notice_answer(
    state: &mut RuneShellState,
    agent: &str,
    notice_id: &str,
    answer: &str,
) {
    let local: NoticeLocalState = local_ui_get_or_default(
        state,
        NOTICE_UI_NAMESPACE,
        &notice_state_key(agent, notice_id),
    );
    if local.pending_request.is_some() {
        return;
    }

    let validated = state.with_workspace(|ws| {
        let overview = read_overview(ws)?;
        let (_, filter) = notice_surface_and_filter(ws, &overview)?;
        if filter.as_deref().is_some_and(|f| f != agent) {
            return None;
        }
        let found_agent = overview.agents.iter().find(|a| a.name == agent)?;
        let notice = found_agent.notices.iter().find(|n| n.id == notice_id)?;
        match &notice.choices {
            None => None,
            Some(choices) if !choices.is_empty() => choices
                .iter()
                .any(|c| c == answer)
                .then(|| (answer.to_owned(), None)),
            Some(_) => {
                let trimmed = answer.trim();
                if trimmed.is_empty() || answer.len() > MAX_ANSWER_BYTES {
                    return None;
                }
                let input_key = answer_input_id(agent, notice_id);
                let current_draft = state
                    .plugin_inputs
                    .get(&input_key)
                    .map(|e| e.text.clone())
                    .or_else(|| {
                        let dkey = draft_key(&input_key);
                        local_ui_get_raw(state, AGENTS_PLUGIN, &dkey)
                            .and_then(|v| v.as_str().map(str::to_owned))
                    })
                    .unwrap_or_else(|| answer.to_owned());
                Some((trimmed.to_owned(), Some(current_draft)))
            }
        }
    });

    let Some((normalized, submitted_draft)) = validated else {
        return;
    };

    dispatch_notice_action(
        state,
        agent,
        notice_id,
        submitted_draft,
        json!({
            "act": "answer",
            "agent": agent,
            "notice": notice_id,
            "answer": normalized,
        }),
    );
}

fn apply_notice_dismiss(
    state: &mut RuneShellState,
    agent: &str,
    notice_id: &str,
) {
    let local: NoticeLocalState = local_ui_get_or_default(
        state,
        NOTICE_UI_NAMESPACE,
        &notice_state_key(agent, notice_id),
    );
    if local.pending_request.is_some() {
        return;
    }

    let live_note = state.with_workspace(|ws| {
        let overview = read_overview(ws)?;
        let (_, filter) = notice_surface_and_filter(ws, &overview)?;
        if filter.as_deref().is_some_and(|f| f != agent) {
            return None;
        }
        let found_agent = overview.agents.iter().find(|a| a.name == agent)?;
        let notice = found_agent.notices.iter().find(|n| n.id == notice_id)?;
        notice.choices.is_none().then_some(())
    });

    if live_note.is_none() {
        return;
    }

    dispatch_notice_action(
        state,
        agent,
        notice_id,
        None,
        json!({
            "act": "dismiss",
            "agent": agent,
            "notice": notice_id,
        }),
    );
}

// ---------------------------------------------------------------------------
// 3. agent_panel handlers
// ---------------------------------------------------------------------------

fn live_panel_agent(state: &RuneShellState) -> Option<(String, StatusData)> {
    state.with_workspace(|ws| {
        let Route::Run(run_id) = ws.route() else {
            return None;
        };
        if ws.synced.closed.contains(run_id) {
            return None;
        }
        let live_run = ws.synced.runs.iter().find(|r| r.id == *run_id)?;
        let agent_name = project_agent_name(ws, live_run.project.as_str())?;
        let overview = read_overview(ws)?;
        let run_str = run_id.0.as_ref();
        let agent = overview.agents.iter().find(|entry| {
            entry.name == agent_name && entry.chat.as_deref() == Some(run_str)
        })?;
        Some((agent.name.clone(), agent.status.clone()))
    })
}

fn apply_agent_panel_open_details(state: &mut RuneShellState) {
    if live_panel_agent(state).is_none() {
        return;
    }
    let already_open = if state.layout.allows_inspector() {
        state.inspector_open
    } else {
        state.overlay.is_inspector()
    };
    if !already_open {
        state.apply(ShellAction::ToggleInspector);
    }
}

fn apply_agent_panel_act(state: &mut RuneShellState, agent: &str, act: &str) {
    let Some((live_agent, status)) = live_panel_agent(state) else {
        return;
    };
    if live_agent != agent {
        return;
    }
    let allowed = match act {
        "pause" => !matches!(status, StatusData::Paused),
        "resume" => matches!(status, StatusData::Paused),
        "allow_more" => matches!(status, StatusData::AtCap),
        _ => false,
    };
    if !allowed {
        return;
    }
    emit_plugin_act(
        state,
        AGENTS_PLUGIN,
        json!({ "act": act, "agent": agent }),
    );
}

// ---------------------------------------------------------------------------
// 4. agent_wakes handlers
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct WakeConfirmState {
    agent: String,
    name: String,
    revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct WakePendingUnschedule {
    agent: String,
    name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct WakePendingItemState {
    pending_request: String,
}

fn clear_wake_confirm(state: &mut RuneShellState, agent: &str) {
    local_ui_remove(
        state,
        WAKES_UI_NAMESPACE,
        &format!("{CONFIRM_PREFIX}{agent}"),
    );
}

fn apply_wakes_open_full(state: &mut RuneShellState, project_id: &str) {
    let live = state.with_workspace(|ws| {
        let overview = read_overview(ws)?;
        wakes_active_placement(ws, &overview)
    });
    let Some(("inspector_preview", agent_name, live_project_id)) = live else {
        return;
    };
    if live_project_id.is_empty() || live_project_id != project_id {
        return;
    }
    clear_wake_confirm(state, &agent_name);
    let mut params = BTreeMap::new();
    params.insert("project".to_owned(), project_id.to_owned());
    params.insert(SECTION_PARAM.to_owned(), WAKES_SECTION.to_owned());
    state.navigate_workspace(Route::Plugin {
        plugin: AGENTS_PLUGIN.to_owned(),
        page: AGENTS_OVERVIEW_PAGE.to_owned(),
        params,
    });
}

fn apply_wakes_back(state: &mut RuneShellState) {
    let live = state.with_workspace(|ws| {
        let overview = read_overview(ws)?;
        let (placement, agent_name, _) = wakes_active_placement(ws, &overview)?;
        (placement == "full_page" && ws.can_go_back()).then_some(agent_name)
    });
    let Some(agent_name) = live else {
        return;
    };
    clear_wake_confirm(state, &agent_name);
    state.update_workspace(|ws| ((), ws.go_back()));
}

fn live_wake_row_revision(
    state: &RuneShellState,
    agent: &str,
    name: &str,
) -> Option<String> {
    let pending = local_ui_get::<WakePendingItemState>(
        state,
        WAKES_UI_NAMESPACE,
        &format!("{PENDING_ITEM_PREFIX}{agent}\u{1f}{name}"),
    )
    .is_some();
    if pending {
        return None;
    }
    state.with_workspace(|ws| {
        let overview = read_overview(ws)?;
        let (_, live_agent, _) = wakes_active_placement(ws, &overview)?;
        if live_agent != agent {
            return None;
        }
        let found = overview.agents.iter().find(|a| a.name == agent)?;
        let item = found.scheduled.iter().find(|s| s.name == name)?;
        let (_, _, _, rev) = scheduled_row_revision(agent, item, false);
        Some(rev)
    })
}

fn apply_wakes_request_unschedule(
    state: &mut RuneShellState,
    agent: &str,
    name: &str,
) {
    let Some(rev) = live_wake_row_revision(state, agent, name) else {
        return;
    };
    local_ui_set(
        state,
        WAKES_UI_NAMESPACE,
        format!("{CONFIRM_PREFIX}{agent}"),
        &WakeConfirmState {
            agent: agent.to_owned(),
            name: name.to_owned(),
            revision: rev,
        },
    );
}

fn apply_wakes_cancel_confirm(state: &mut RuneShellState) {
    let live_agent = state.with_workspace(|ws| {
        let overview = read_overview(ws)?;
        wakes_active_placement(ws, &overview).map(|(_, a, _)| a)
    });
    if let Some(agent) = live_agent {
        clear_wake_confirm(state, &agent);
    }
}

fn apply_wakes_confirm_unschedule(
    state: &mut RuneShellState,
    agent: &str,
    name: &str,
) {
    let Some(live_rev) = live_wake_row_revision(state, agent, name) else {
        return;
    };
    let Some(confirm) = local_ui_get::<WakeConfirmState>(
        state,
        WAKES_UI_NAMESPACE,
        &format!("{CONFIRM_PREFIX}{agent}"),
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
    let request = Uuid::new_v4().to_string();
    local_ui_set(
        state,
        WAKES_UI_NAMESPACE,
        format!("{PENDING_REQ_PREFIX}{request}"),
        &WakePendingUnschedule {
            agent: agent.to_owned(),
            name: name.to_owned(),
        },
    );
    local_ui_set(
        state,
        WAKES_UI_NAMESPACE,
        format!("{PENDING_ITEM_PREFIX}{agent}\u{1f}{name}"),
        &WakePendingItemState {
            pending_request: request.clone(),
        },
    );
    emit_plugin_act_with_request(
        state,
        AGENTS_PLUGIN,
        json!({
            "act": "unschedule",
            "agent": agent,
            "name": name,
        }),
        Some(request),
    );
}

// ---------------------------------------------------------------------------
// 5. agent_settings handlers
// ---------------------------------------------------------------------------

fn apply_agent_settings_select(
    state: &mut RuneShellState,
    field: &str,
    choice_id: &str,
) {
    let payload = state.with_workspace(|ws| {
        let Route::Plugin {
            plugin,
            page,
            params,
        } = ws.route()
        else {
            return None;
        };
        if plugin != AGENTS_PLUGIN || page != AGENTS_SETTINGS_PAGE {
            return None;
        }
        let scope_project =
            params.get(PROJECT_PARAM).filter(|p| !p.is_empty()).cloned();
        let (stored, raw_settings, error) =
            catalog_settings_in::<AgentStoredSettings>(
                ws,
                AGENTS_PLUGIN,
                scope_project.as_deref(),
                "Stored agent settings could not be read; showing defaults.",
            );
        let overview = catalog_plugin_data_raw(ws, AGENTS_PLUGIN);
        let (models, _) = agent_settings_models(overview);

        let encoded = match field {
            "model" => models
                .iter()
                .any(|m| m == choice_id)
                .then(|| Value::String(choice_id.to_owned()))?,
            "effort" => EFFORTS
                .contains(&choice_id)
                .then(|| Value::String(choice_id.to_owned()))?,
            "daily_cap" => {
                let cap = choice_id.parse::<u64>().ok()?;
                CAPS.contains(&cap).then(|| Value::from(cap))?
            }
            "window_secs" => {
                let secs = choice_id.parse::<u64>().ok()?;
                WINDOWS.contains(&secs).then(|| Value::from(secs))?
            }
            _ => return None,
        };

        let mut merged = serde_json::to_value(&stored).ok()?;
        let object = merged.as_object_mut()?;
        if let Some(Value::Object(existing)) = &raw_settings
            && error.is_none()
        {
            for (k, v) in existing {
                object.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        object.insert(field.to_owned(), encoded);
        serde_json::from_value::<AgentStoredSettings>(merged.clone()).ok()?;
        Some((scope_project, merged))
    });

    if let Some((scope_project, settings)) = payload {
        state
            .pending_workspace_events
            .push(WorkspaceEvent::PluginSettings {
                plugin: AGENTS_PLUGIN.to_owned(),
                project: scope_project,
                settings: Some(settings),
            });
    }
}

// ---------------------------------------------------------------------------
// 6. plugin_details handlers
// ---------------------------------------------------------------------------

fn find_plugin_target(
    state: &RuneShellState,
    id: &str,
) -> Option<(String, bool)> {
    state.with_workspace(|ws| {
        let entries = catalog_plugin_data_raw(ws, LUAU_PLUGINS_MANAGER)?
            .get("plugins")?
            .as_array()?;
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for entry in entries {
            if let Some(name) = entry.get("name").and_then(Value::as_str) {
                *counts.entry(name).or_insert(0) += 1;
            }
        }
        for entry in entries {
            if plugin_entry_id(entry) == id {
                let name = entry.get("name")?.as_str()?.trim();
                if name.is_empty() {
                    return None;
                }
                let dup = counts.get(name).copied().unwrap_or(0) > 1;
                return Some((name.to_owned(), dup));
            }
        }
        None
    })
}

fn apply_plugin_details_open_package(state: &mut RuneShellState, id: &str) {
    let Some((name, duplicate_name)) = find_plugin_target(state, id) else {
        return;
    };
    let mut params = BTreeMap::new();
    params.insert(ENTRY.to_owned(), name);
    if duplicate_name {
        params.insert(PACKAGE_ID_PARAM.to_owned(), id.to_owned());
    }
    state.navigate_workspace(Route::Plugin {
        plugin: LUAU_PLUGINS_MANAGER.to_owned(),
        page: LUAU_PLUGINS_PAGE.to_owned(),
        params,
    });
}

fn apply_plugin_details_toggle_test(state: &mut RuneShellState, id: &str) {
    let mut expanded: BTreeSet<String> = local_ui_get_or_default(
        state,
        PLUGIN_DETAILS_UI_NAMESPACE,
        PLUGIN_DETAILS_EXPANDED_KEY,
    );
    if !expanded.remove(id) {
        if expanded.len() >= MAX_EXPANDED_TESTS {
            expanded.clear();
        }
        expanded.insert(id.to_owned());
    }
    local_ui_set(
        state,
        PLUGIN_DETAILS_UI_NAMESPACE,
        PLUGIN_DETAILS_EXPANDED_KEY,
        &expanded,
    );
}

fn apply_plugin_details_set_enabled(
    state: &mut RuneShellState,
    id: &str,
    enabled: bool,
) {
    let Some((name, _)) = find_plugin_target(state, id) else {
        return;
    };
    emit_plugin_act(
        state,
        LUAU_PLUGINS_MANAGER,
        json!({
            "act": "set_enabled",
            "plugin": name,
            "enabled": enabled,
        }),
    );
}

fn apply_plugin_details_builtin_act(
    state: &mut RuneShellState,
    id: &str,
    act: &str,
) {
    let Some((name, _)) = find_plugin_target(state, id) else {
        return;
    };
    emit_plugin_act(
        state,
        LUAU_PLUGINS_MANAGER,
        json!({ "act": act, "plugin": name }),
    );
}

fn apply_plugin_details_approve(state: &mut RuneShellState, id: &str) {
    let target = state.with_workspace(|ws| {
        let Route::Plugin {
            plugin,
            page,
            params,
        } = ws.route()
        else {
            return None;
        };
        if plugin != LUAU_PLUGINS_MANAGER
            || page != LUAU_PLUGINS_PAGE
            || params.contains_key("page")
        {
            return None;
        }
        let requested_entry = params.get(ENTRY).map(String::as_str)?;
        let requested_id = params.get(PACKAGE_ID_PARAM).map(String::as_str);
        let entries = catalog_plugin_data_raw(ws, LUAU_PLUGINS_MANAGER)?
            .get("plugins")?
            .as_array()?;
        entries.iter().find_map(|entry| {
            let entry_id = plugin_entry_id(entry);
            if entry_id != id
                || requested_id.is_some_and(|wanted| wanted != entry_id)
            {
                return None;
            }
            let name = entry.get("name")?.as_str()?;
            if name != requested_entry {
                return None;
            }
            let standing = entry.get("standing")?;
            if standing.get("state").and_then(Value::as_str) != Some("waiting")
            {
                return None;
            }
            let approval_digest = entry
                .get("approval_digest")
                .and_then(Value::as_str)
                .filter(|d| !d.is_empty())?;
            Some((
                name.to_owned(),
                approval_digest.to_owned(),
                standing_grown(Some(standing)),
            ))
        })
    });

    if let Some((plugin_name, approval_digest, grown)) = target {
        emit_plugin_act(
            state,
            LUAU_PLUGINS_MANAGER,
            json!({
                "act": "allow",
                "plugin": plugin_name,
                "digest": approval_digest,
                "grown": grown,
            }),
        );
    }
}

// ---------------------------------------------------------------------------
// 7. mcp_editor handlers
// ---------------------------------------------------------------------------

fn live_mcp_scope(state: &RuneShellState) -> Option<(McpScope, String)> {
    state.with_workspace(|ws| {
        let project = mcp_route_project(state, ws)?;
        let scope = project
            .map_or(McpScope::Global, |p| McpScope::Project { project: p });
        Some((scope, ws.replica().to_string()))
    })
}

fn load_mcp_scoped(
    state: &RuneShellState,
    scope: &McpScope,
) -> McpScopedEditorState {
    local_ui_get_or_default(state, MCP_PLUGIN, &mcp_editor_state_key(scope))
}

fn store_mcp_scoped(
    state: &mut RuneShellState,
    scope: &McpScope,
    scoped: &McpScopedEditorState,
) {
    local_ui_set(state, MCP_PLUGIN, mcp_editor_state_key(scope), scoped);
}

fn reset_mcp_draft(
    scoped: &mut McpScopedEditorState,
    mode: Option<McpEditorMode>,
    initial_digest: String,
) {
    scoped.mode = mode;
    scoped.draft_version = scoped.draft_version.saturating_add(1);
    scoped.initial_digest = initial_digest;
    scoped.validation = McpValidationState::Unchecked;
    scoped.validation_error = None;
    scoped.request_token = None;
    if !matches!(scoped.phase, McpSavePhase::Saving { .. }) {
        scoped.phase = McpSavePhase::Idle;
    }
}

fn set_mcp_invalid(scoped: &mut McpScopedEditorState, message: String) {
    scoped.validation = McpValidationState::Invalid {
        message: message.clone(),
    };
    scoped.validation_error = Some(message);
    scoped.phase = McpSavePhase::Idle;
    scoped.request_token = None;
}

fn redact_validation_error(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return "Invalid server configuration.".to_owned();
    }
    let lower = trimmed.to_ascii_lowercase();
    const SENSITIVE_MARKERS: [&str; 12] = [
        "authorization",
        "bearer ",
        "x-api-key",
        "api_key",
        "apikey",
        "secret",
        "password",
        "token",
        "sk-",
        "ghp_",
        "xoxb-",
        "private_key",
    ];
    if SENSITIVE_MARKERS.iter().any(|m| lower.contains(m)) {
        return "Server configuration error (credential details redacted)."
            .to_owned();
    }
    let mut out = trimmed.to_owned();
    if out.len() > MAX_ERROR_BYTES {
        out.truncate(out.floor_char_boundary(MAX_ERROR_BYTES));
    }
    out
}

fn user_names_from(data: Option<&Value>) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let Some(data) = data else {
        return names;
    };
    if let Some(list) = data["user_names"].as_array() {
        for item in list {
            if let Some(name) = item.as_str() {
                names.insert(name.to_owned());
            }
        }
    }
    if let Some(servers) = data["servers"].as_array() {
        for row in servers {
            if row["defined"].as_str() == Some("user")
                && let Some(name) = row["name"].as_str()
            {
                names.insert(name.to_owned());
            }
        }
    }
    names
}

fn settings_entry_json(data: Option<&Value>, name: &str) -> Option<String> {
    let servers = data.and_then(|v| v["servers"].as_array())?;
    let row = servers.iter().find(|row| {
        row["defined"].as_str() == Some("settings")
            && row["name"].as_str() == Some(name)
    })?;
    let entry = row.get("entry").filter(|v| !v.is_null())?;
    serde_json::to_string_pretty(entry).ok()
}

fn validate_mcp_entry(
    mode: &McpEditorMode,
    raw_name: &str,
    raw_entry: &str,
    user_names: &BTreeSet<String>,
) -> Result<(String, Value), String> {
    let name = match mode {
        McpEditorMode::Add => raw_name.trim().to_owned(),
        McpEditorMode::Edit { name } => name.trim().to_owned(),
    };
    if !valid_server_name(&name) {
        return Err(redact_validation_error(
            "Server name must use letters, digits, '-' or '_'.",
        ));
    }
    if matches!(mode, McpEditorMode::Add) && user_names.contains(&name) {
        return Err(redact_validation_error(&format!(
            "Your file mcp.json already has a server named `{name}`: edit it there, or pick another name."
        )));
    }
    let parsed: Value = serde_json::from_str(raw_entry).map_err(|err| {
        redact_validation_error(&format!(
            "The entry is not valid JSON (line {}, column {}).",
            err.line(),
            err.column()
        ))
    })?;
    let Some(obj) = parsed.as_object() else {
        return Err(redact_validation_error(
            "The server entry must be a JSON object.",
        ));
    };
    let has_command = obj
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let has_url = obj
        .get("url")
        .and_then(Value::as_str)
        .is_some_and(|s| s.starts_with("http://") || s.starts_with("https://"));
    if !has_command && !has_url {
        return Err(redact_validation_error(
            "The server entry must include a non-empty \"command\" or an http(s) \"url\".",
        ));
    }
    for map_key in ["headers", "env"] {
        if let Some(section) = obj.get(map_key) {
            let Some(map) = section.as_object() else {
                return Err(redact_validation_error(
                    "Headers and environment entries must be JSON objects of strings.",
                ));
            };
            if map.values().any(|v| !v.is_string()) {
                return Err(redact_validation_error(
                    "Headers and environment entries must be JSON objects of strings.",
                ));
            }
        }
    }
    Ok((name, parsed))
}

fn submit_mcp_save(
    state: &mut RuneShellState,
    scope: &McpScope,
    window_id: &str,
    mode: &McpEditorMode,
    scoped: &mut McpScopedEditorState,
) {
    let raw_name = plugin_input_text(state, &mcp_name_input_key(scope));
    let raw_entry = plugin_input_text(state, &mcp_entry_input_key(scope));
    let user_names = state.with_workspace(|ws| {
        user_names_from(mcp_scoped_plugin_data(state, ws, scope.project()))
    });
    match validate_mcp_entry(mode, &raw_name, &raw_entry, &user_names) {
        Ok((name, entry)) => {
            let request_id = Uuid::new_v4().to_string();
            let submitted_version = scoped.draft_version;
            let act_kind = match mode {
                McpEditorMode::Add => "add",
                McpEditorMode::Edit { .. } => "edit",
            };
            scoped.validation = McpValidationState::Valid;
            scoped.validation_error = None;
            scoped.request_token = None;
            scoped.phase = McpSavePhase::Saving {
                request_id: request_id.clone(),
                submitted_version,
            };
            scoped.pending_save = Some(McpPendingSave {
                correlation: McpCorrelationKey {
                    window_id: window_id.to_owned(),
                    scope: scope.clone(),
                    request_id: request_id.clone(),
                    submitted_version,
                },
                abandoned: false,
                acked: false,
            });
            emit_plugin_act_with_request(
                state,
                MCP_PLUGIN,
                json!({
                    "act": act_kind,
                    "name": name,
                    "entry": entry,
                }),
                Some(request_id),
            );
        }
        Err(message) => set_mcp_invalid(scoped, message),
    }
}

fn apply_mcp_editor_open_add(state: &mut RuneShellState, scope: &McpScope) {
    let Some((live_scope, _)) = live_mcp_scope(state) else {
        return;
    };
    if &live_scope != scope {
        return;
    }
    let mut scoped = load_mcp_scoped(state, scope);
    if scoped.mode.is_some() {
        return;
    }
    reset_mcp_draft(&mut scoped, Some(McpEditorMode::Add), digest(("", "")));
    plugin_input_set(state, mcp_name_input_key(scope), String::new(), false);
    plugin_input_set(state, mcp_entry_input_key(scope), String::new(), true);
    store_mcp_scoped(state, scope, &scoped);
}

fn apply_mcp_editor_open_edit(
    state: &mut RuneShellState,
    scope: &McpScope,
    name: &str,
) {
    let Some((live_scope, _)) = live_mcp_scope(state) else {
        return;
    };
    if &live_scope != scope || !valid_server_name(name) {
        return;
    }
    let mut scoped = load_mcp_scoped(state, scope);
    if scoped.mode.is_some() {
        return;
    }
    let entry = state.with_workspace(|ws| {
        settings_entry_json(
            mcp_scoped_plugin_data(state, ws, scope.project()),
            name,
        )
    });
    let Some(entry) = entry else {
        return;
    };
    reset_mcp_draft(
        &mut scoped,
        Some(McpEditorMode::Edit {
            name: name.to_owned(),
        }),
        digest((name, entry.as_str())),
    );
    plugin_input_set(state, mcp_name_input_key(scope), name.to_owned(), false);
    plugin_input_set(state, mcp_entry_input_key(scope), entry, true);
    store_mcp_scoped(state, scope, &scoped);
}

fn apply_mcp_editor_request_save(
    state: &mut RuneShellState,
    scope: &McpScope,
    draft_version: u64,
) {
    if state.remote_connection() == Some(false) {
        return;
    }
    let Some((live_scope, _)) = live_mcp_scope(state) else {
        return;
    };
    if &live_scope != scope {
        return;
    }
    let mut scoped = load_mcp_scoped(state, scope);
    let Some(mode) = scoped.mode.clone() else {
        return;
    };
    if scoped.draft_version != draft_version
        || matches!(scoped.phase, McpSavePhase::Saving { .. })
    {
        return;
    }
    let raw_name = plugin_input_text(state, &mcp_name_input_key(scope));
    let raw_entry = plugin_input_text(state, &mcp_entry_input_key(scope));
    let user_names = state.with_workspace(|ws| {
        user_names_from(mcp_scoped_plugin_data(state, ws, scope.project()))
    });
    match validate_mcp_entry(&mode, &raw_name, &raw_entry, &user_names) {
        Ok(_) => {
            scoped.validation = McpValidationState::Valid;
            scoped.validation_error = None;
            scoped.phase = McpSavePhase::Confirming;
            scoped.request_token = Some(Uuid::new_v4().to_string());
        }
        Err(message) => set_mcp_invalid(&mut scoped, message),
    }
    store_mcp_scoped(state, scope, &scoped);
}

fn apply_mcp_editor_confirm_save(
    state: &mut RuneShellState,
    scope: &McpScope,
    request_token: &str,
    draft_version: u64,
) {
    if state.remote_connection() == Some(false) {
        return;
    }
    let Some((live_scope, window_id)) = live_mcp_scope(state) else {
        return;
    };
    if &live_scope != scope {
        return;
    }
    let mut scoped = load_mcp_scoped(state, scope);
    let Some(mode) = scoped.mode.clone() else {
        return;
    };
    if scoped.draft_version != draft_version
        || !matches!(scoped.phase, McpSavePhase::Confirming)
        || scoped.request_token.as_deref() != Some(request_token)
        || scoped.pending_save.is_some()
    {
        return;
    }
    submit_mcp_save(state, scope, &window_id, &mode, &mut scoped);
    store_mcp_scoped(state, scope, &scoped);
}

fn apply_mcp_editor_retry_save(
    state: &mut RuneShellState,
    scope: &McpScope,
    draft_version: u64,
) {
    if state.remote_connection() == Some(false) {
        return;
    }
    let Some((live_scope, window_id)) = live_mcp_scope(state) else {
        return;
    };
    if &live_scope != scope {
        return;
    }
    let mut scoped = load_mcp_scoped(state, scope);
    let Some(mode) = scoped.mode.clone() else {
        return;
    };
    if scoped.draft_version != draft_version
        || !matches!(scoped.phase, McpSavePhase::Rejected { .. })
        || scoped.pending_save.is_some()
    {
        return;
    }
    submit_mcp_save(state, scope, &window_id, &mode, &mut scoped);
    store_mcp_scoped(state, scope, &scoped);
}

fn apply_mcp_editor_cancel(state: &mut RuneShellState, scope: &McpScope) {
    let Some((live_scope, _)) = live_mcp_scope(state) else {
        return;
    };
    if &live_scope != scope {
        return;
    }
    let mut scoped = load_mcp_scoped(state, scope);
    if let Some(pending) = scoped.pending_save.as_mut() {
        pending.abandoned = true;
    }
    state.plugin_inputs.remove(&mcp_name_input_key(scope));
    state.plugin_inputs.remove(&mcp_entry_input_key(scope));
    reset_mcp_draft(&mut scoped, None, String::new());
    store_mcp_scoped(state, scope, &scoped);
}

// ---------------------------------------------------------------------------
// 8. mcp_actions handlers
// ---------------------------------------------------------------------------

fn clear_mcp_pending_removal(state: &mut RuneShellState, scope: &McpScope) {
    local_ui_remove(state, MCP_PLUGIN, &mcp_removal_transient_key(scope));
}

fn apply_mcp_actions_arm_remove(
    state: &mut RuneShellState,
    server_id: &str,
    scope: &McpScope,
) {
    let offline = state.remote_connection() == Some(false);
    if offline {
        return;
    }
    let Some((live_scope, _)) = live_mcp_scope(state) else {
        return;
    };
    if &live_scope != scope {
        return;
    }
    let pending = state.with_workspace(|ws| {
        let rows = mcp_action_rows(state, ws, scope, offline);
        let row = rows.iter().find(|r| {
            r.server_id == server_id
                && r.scope == *scope
                && r.can_remove
                && is_valid_entry_hash(&r.entry_hash)
        })?;
        Some(McpPendingRemoval {
            server_id: row.server_id.clone(),
            name: row.name.clone(),
            scope: scope.clone(),
            entry_hash: row.entry_hash.clone(),
            revision: digest((scope, offline, &rows)),
        })
    });
    if let Some(pending) = pending {
        local_ui_set(
            state,
            MCP_PLUGIN,
            mcp_removal_transient_key(scope),
            &pending,
        );
    }
}

fn apply_mcp_actions_cancel_remove(
    state: &mut RuneShellState,
    scope: &McpScope,
) {
    let Some((live_scope, _)) = live_mcp_scope(state) else {
        return;
    };
    if &live_scope != scope {
        return;
    }
    clear_mcp_pending_removal(state, scope);
}

fn apply_mcp_actions_confirm_remove(
    state: &mut RuneShellState,
    server_id: &str,
    name: &str,
    scope: &McpScope,
    entry_hash: &str,
) {
    let Some((live_scope, _)) = live_mcp_scope(state) else {
        return;
    };
    if &live_scope != scope {
        return;
    }
    clear_mcp_pending_removal(state, scope);
    let offline = state.remote_connection() == Some(false);
    if offline || !is_valid_entry_hash(entry_hash) {
        return;
    }
    let still_matches = state.with_workspace(|ws| {
        mcp_action_rows(state, ws, scope, offline)
            .iter()
            .any(|row| {
                row.server_id == server_id
                    && row.name == name
                    && row.scope == *scope
                    && row.can_remove
                    && row.entry_hash == entry_hash
            })
    });
    if !still_matches {
        return;
    }
    emit_plugin_act(
        state,
        MCP_PLUGIN,
        json!({
            "act": "remove",
            "name": name,
            "expected": entry_hash,
        }),
    );
}

fn apply_mcp_actions_connect(
    state: &mut RuneShellState,
    server_id: &str,
    scope: &McpScope,
) {
    let offline = state.remote_connection() == Some(false);
    if offline {
        return;
    }
    let Some((live_scope, _)) = live_mcp_scope(state) else {
        return;
    };
    if &live_scope != scope {
        return;
    }
    let server_name = state.with_workspace(|ws| {
        mcp_action_rows(state, ws, scope, offline)
            .into_iter()
            .find(|r| {
                r.server_id == server_id && r.scope == *scope && r.can_connect
            })
            .map(|r| r.name)
    });
    if let Some(name) = server_name {
        emit_plugin_act(
            state,
            MCP_PLUGIN,
            json!({
                "act": "reconnect",
                "project": scope.project(),
                "server": name,
            }),
        );
    }
}

fn apply_mcp_actions_authorize(
    state: &mut RuneShellState,
    server_id: &str,
    scope: &McpScope,
) {
    let offline = state.remote_connection() == Some(false);
    if offline {
        return;
    }
    let Some((live_scope, _)) = live_mcp_scope(state) else {
        return;
    };
    if &live_scope != scope {
        return;
    }
    let server_name = state.with_workspace(|ws| {
        mcp_action_rows(state, ws, scope, offline)
            .into_iter()
            .find(|r| {
                r.server_id == server_id && r.scope == *scope && r.can_authorize
            })
            .map(|r| r.name)
    });
    if let Some(name) = server_name {
        emit_plugin_act(
            state,
            MCP_PLUGIN,
            json!({
                "act": "sign_in",
                "project": scope.project(),
                "server": name,
            }),
        );
    }
}

fn apply_mcp_actions_toggle_enable(
    state: &mut RuneShellState,
    server_id: &str,
    scope: &McpScope,
    enabled: bool,
) {
    let offline = state.remote_connection() == Some(false);
    if offline {
        return;
    }
    let Some((live_scope, _)) = live_mcp_scope(state) else {
        return;
    };
    if &live_scope != scope {
        return;
    }
    let server_name = state.with_workspace(|ws| {
        mcp_action_rows(state, ws, scope, offline)
            .into_iter()
            .find(|r| {
                r.server_id == server_id
                    && r.scope == *scope
                    && r.can_toggle
                    && r.enabled != enabled
            })
            .map(|r| r.name)
    });
    if let Some(name) = server_name {
        emit_plugin_act(
            state,
            MCP_PLUGIN,
            json!({
                "act": "enable",
                "project": scope.project(),
                "name": name,
                "enabled": enabled,
            }),
        );
    }
}

// ---------------------------------------------------------------------------
// 9. mcp_contributions handlers
// ---------------------------------------------------------------------------

fn mcp_contrib_allowed(state: &RuneShellState) -> bool {
    !state
        .plugins
        .iter()
        .any(|p| p.name == MCP_PLUGIN && !p.enabled)
}

fn apply_mcp_contrib_open_servers(state: &mut RuneShellState, project: &str) {
    if !mcp_contrib_allowed(state) || project.is_empty() {
        return;
    }
    let valid = state.with_workspace(|ws| {
        ws.synced
            .catalog
            .listed_projects()
            .any(|row| row.id.as_str() == project)
    });
    if !valid {
        return;
    }
    state.navigate_workspace(Route::Plugin {
        plugin: MCP_PLUGIN.to_owned(),
        page: MCP_SERVERS_PAGE.to_owned(),
        params: BTreeMap::from([("project".to_owned(), project.to_owned())]),
    });
}

fn apply_mcp_contrib_pending(
    state: &mut RuneShellState,
    project: &str,
    server: &str,
    hash: &str,
    act: &str,
) {
    if !mcp_contrib_allowed(state)
        || state.remote_connection() == Some(false)
        || project.is_empty()
        || !valid_server_name(server)
        || hash.is_empty()
    {
        return;
    }
    let matches_live = state.with_workspace(|ws| {
        let row = ws
            .synced
            .catalog
            .listed_projects()
            .find(|p| p.id.as_str() == project)?;
        let pending =
            row.plugins.get(MCP_PLUGIN)?.json()["pending"].as_array()?;
        let found = pending.iter().any(|item| {
            item["later"].as_bool() != Some(true)
                && item["name"].as_str() == Some(server)
                && item["hash"].as_str() == Some(hash)
        });
        found.then_some(())
    });
    if matches_live.is_none() {
        return;
    }
    emit_plugin_act(
        state,
        MCP_PLUGIN,
        json!({
            "act": act,
            "project": project,
            "server": server,
            "hash": hash,
        }),
    );
}

fn apply_mcp_contrib_server(
    state: &mut RuneShellState,
    project: Option<&str>,
    server: &str,
    sign_in: bool,
) {
    if !mcp_contrib_allowed(state)
        || state.remote_connection() == Some(false)
        || !valid_server_name(server)
    {
        return;
    }
    let matches_live = state.with_workspace(|ws| {
        let raw = match project {
            Some(pid) => ws
                .synced
                .catalog
                .listed_projects()
                .find(|p| p.id.as_str() == pid)?
                .plugins
                .get(MCP_PLUGIN)?
                .json(),
            None => ws.synced.catalog.plugin_data.get(MCP_PLUGIN)?.json(),
        };
        let servers = raw["servers"].as_array()?;
        let found = servers.iter().any(|row| {
            row["name"].as_str() == Some(server)
                && row["enabled"].as_bool() == Some(true)
                && (!sign_in
                    || (row["state"].as_str() == Some("needs-auth")
                        && row.get("auth").is_some_and(|v| !v.is_null())))
        });
        found.then_some(())
    });
    if matches_live.is_none() {
        return;
    }
    emit_plugin_act(
        state,
        MCP_PLUGIN,
        json!({
            "act": if sign_in { "sign_in" } else { "reconnect" },
            "project": project,
            "server": server,
        }),
    );
}

// ---------------------------------------------------------------------------
// 10. direnv_settings handlers
// ---------------------------------------------------------------------------

fn apply_direnv_settings_toggle(
    state: &mut RuneShellState,
    project_id: &str,
    repo_id: &str,
    load: bool,
    content_digest: &str,
) {
    let valid = state.with_workspace(|ws| {
        let Route::Plugin {
            plugin,
            page,
            params,
        } = ws.route()
        else {
            return false;
        };
        if plugin != DIRENV_PLUGIN || page != DIRENV_SETTINGS_PAGE {
            return false;
        }
        let scope_project =
            params.get(PROJECT_PARAM).filter(|p| !p.is_empty()).cloned();
        if scope_project
            .as_deref()
            .is_some_and(|scope| scope != project_id)
        {
            return false;
        }
        let stored: DirenvStoredSettings = catalog_settings_or_default(
            ws,
            DIRENV_PLUGIN,
            scope_project.as_deref(),
        );
        let asked_digests =
            direnv_live_asked_digests(ws, scope_project.as_deref());

        let mut direnv_available = true;
        let mut matched = false;
        for project in &ws.synced.catalog.projects {
            let pid = project.id.0.as_str();
            if scope_project.as_deref().is_some_and(|scope| scope != pid) {
                continue;
            }
            let Some(plugin_value) = project.plugins.get(DIRENV_PLUGIN) else {
                continue;
            };
            let Ok(data) = serde_json::from_value::<DirenvProjectData>(
                plugin_value.json().clone(),
            ) else {
                direnv_available = false;
                continue;
            };
            direnv_available &= data.direnv;
            if pid == project_id && data.envrc.iter().any(|r| r == repo_id) {
                let enabled = stored.repos.get(repo_id).copied() == Some(true);
                let live_digest = data
                    .digests
                    .get(repo_id)
                    .filter(|d| !d.is_empty())
                    .cloned()
                    .or_else(|| {
                        asked_digests
                            .get(&(project_id.to_owned(), repo_id.to_owned()))
                            .cloned()
                    })
                    .unwrap_or_else(|| {
                        digest(("envrc-repo", project_id, repo_id))
                    });
                if live_digest == content_digest && load == !enabled {
                    matched = true;
                }
            }
        }
        direnv_available && matched
    });

    if !valid {
        return;
    }
    emit_plugin_act(
        state,
        DIRENV_PLUGIN,
        json!({
            "act": "decide",
            "repo": repo_id,
            "load": load,
        }),
    );
}

// ---------------------------------------------------------------------------
// 11. direnv_contributions handlers
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct DirenvActiveReview {
    project_id: String,
    repo: String,
    content_digest: String,
}

fn apply_direnv_contrib_reload(state: &mut RuneShellState, run_id: &str) {
    let valid = state.with_workspace(|ws| {
        let Route::Run(active_run_id) = ws.route() else {
            return false;
        };
        if active_run_id.0.as_ref() != run_id {
            return false;
        }
        ws.synced
            .runs
            .iter()
            .find(|r| r.id == *active_run_id)
            .and_then(read_direnv_run_record)
            .is_some_and(|rec| matches!(rec, DirenvRecord::Failed { .. }))
    });
    if !valid {
        return;
    }
    emit_plugin_act_with_request(
        state,
        DIRENV_PLUGIN,
        json!({ "act": "reload", "run": run_id }),
        Some(Uuid::new_v4().to_string()),
    );
}

fn apply_direnv_contrib_open_review(
    state: &mut RuneShellState,
    project_id: &str,
    repo: &str,
    content_digest: &str,
) {
    if project_id.is_empty() || repo.is_empty() || content_digest.is_empty() {
        return;
    }
    let valid = state.with_workspace(|ws| {
        if ws
            .active_project_id()
            .is_some_and(|active| active.as_str() != project_id)
        {
            return false;
        }
        ws.synced.runs.iter().any(|run| {
            run.status.is_live()
                && run.project.as_str() == project_id
                && matches!(
                    read_direnv_run_record(run),
                    Some(DirenvRecord::Asked {
                        repo: ref live_repo,
                        ref envrc,
                    }) if live_repo == repo
                        && envrc_content_digest(project_id, live_repo, envrc)
                            == content_digest
                )
        })
    });
    if !valid {
        return;
    }
    local_ui_set(
        state,
        DIRENV_UI_NAMESPACE,
        DIRENV_ACTIVE_REVIEW_KEY,
        &DirenvActiveReview {
            project_id: project_id.to_owned(),
            repo: repo.to_owned(),
            content_digest: content_digest.to_owned(),
        },
    );
}

fn apply_direnv_contrib_toggle_menu(
    state: &mut RuneShellState,
    project_id: &str,
    repo: &str,
    load: bool,
) {
    let valid = state.with_workspace(|ws| {
        if ws
            .active_project_id()
            .is_none_or(|active| active.as_str() != project_id)
        {
            return false;
        }
        let Some(raw) = ws
            .synced
            .catalog
            .projects
            .iter()
            .find(|p| !p.hidden && p.id.as_str() == project_id)
            .and_then(|p| p.plugins.get(DIRENV_PLUGIN))
        else {
            return false;
        };
        let Ok(data) =
            serde_json::from_value::<DirenvProjectData>(raw.json().clone())
        else {
            return false;
        };
        if !data.direnv || !data.envrc.iter().any(|r| r == repo) {
            return false;
        }
        let settings: DirenvStoredSettings =
            catalog_settings_or_default(ws, DIRENV_PLUGIN, None);
        let enabled = settings.repos.get(repo) == Some(&true);
        load == !enabled
    });
    if !valid {
        return;
    }
    local_ui_remove(
        state,
        DIRENV_UI_NAMESPACE,
        &format!("{DIRENV_DECIDED_PREFIX}{project_id}\u{1f}{repo}"),
    );
    emit_plugin_act_with_request(
        state,
        DIRENV_PLUGIN,
        json!({ "act": "decide", "repo": repo, "load": load }),
        Some(Uuid::new_v4().to_string()),
    );
}

// ---------------------------------------------------------------------------
// Host completion callbacks & native slot helpers
// ---------------------------------------------------------------------------

pub(crate) fn bump_mcp_draft_version(
    state: &mut RuneShellState,
    scope: &McpScope,
) {
    let mut scoped = load_mcp_scoped(state, scope);
    if scoped.mode.is_none() {
        return;
    }
    scoped.draft_version = scoped.draft_version.saturating_add(1);
    scoped.validation = McpValidationState::Unchecked;
    scoped.validation_error = None;
    scoped.request_token = None;
    if matches!(
        scoped.phase,
        McpSavePhase::Rejected { .. } | McpSavePhase::Saved
    ) {
        scoped.phase = McpSavePhase::Idle;
    }
    store_mcp_scoped(state, scope, &scoped);
}

pub(crate) fn finish_mcp_save(
    state: &mut RuneShellState,
    plugin: &str,
    request: &str,
    error: Option<&str>,
) -> bool {
    if plugin != MCP_PLUGIN || request.is_empty() {
        return false;
    }
    let window_id = state.with_workspace(|ws| ws.replica().to_string());
    let found = state.local_plugin_ui.get(MCP_PLUGIN).and_then(|map| {
        map.iter().find_map(|(key, value)| {
            if !key.starts_with("client-mcp-editor.") {
                return None;
            }
            let scoped =
                serde_json::from_value::<McpScopedEditorState>(value.clone())
                    .ok()?;
            (scoped.pending_save.as_ref()?.correlation.request_id == request)
                .then(|| (key.clone(), scoped))
        })
    });
    let Some((key, mut scoped)) = found else {
        return false;
    };
    let Some(pending) = scoped.pending_save.take() else {
        return false;
    };
    let scope = pending.correlation.scope.clone();
    let exact_match = !pending.abandoned
        && pending.correlation.window_id == window_id
        && pending.correlation.scope == scope
        && pending.correlation.request_id == request
        && pending.correlation.submitted_version == scoped.draft_version;

    if exact_match {
        match error {
            Some(err) => {
                scoped.phase = McpSavePhase::Rejected {
                    message: redact_validation_error(err),
                };
            }
            None => {
                state.plugin_inputs.remove(&mcp_name_input_key(&scope));
                state.plugin_inputs.remove(&mcp_entry_input_key(&scope));
                scoped.mode = None;
                scoped.phase = McpSavePhase::Saved;
                scoped.validation = McpValidationState::Unchecked;
                scoped.validation_error = None;
                scoped.request_token = None;
                scoped.initial_digest.clear();
            }
        }
    } else if matches!(
        &scoped.phase,
        McpSavePhase::Saving { request_id, .. } if request_id == request
    ) {
        scoped.phase = McpSavePhase::Idle;
    }

    local_ui_set(state, MCP_PLUGIN, key, &scoped);
    true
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
    let key = format!("{PENDING_REQ_PREFIX}{request}");
    let pending: Option<PendingNotice> = state
        .local_plugin_ui
        .get_mut(NOTICE_UI_NAMESPACE)
        .and_then(|map| map.remove(&key))
        .and_then(|value| serde_json::from_value(value).ok());
    let Some(pending) = pending else {
        return;
    };

    let state_key = notice_state_key(&pending.agent, &pending.notice_id);
    let current: NoticeLocalState =
        local_ui_get_or_default(state, NOTICE_UI_NAMESPACE, &state_key);
    if current.pending_request.as_deref() != Some(request) {
        return;
    }

    match error {
        Some(message) => {
            local_ui_set(
                state,
                NOTICE_UI_NAMESPACE,
                state_key,
                &NoticeLocalState {
                    pending_request: None,
                    error: Some(crate::shell::luau_root::display_capped(
                        message, 240,
                    )),
                },
            );
        }
        None => {
            local_ui_remove(state, NOTICE_UI_NAMESPACE, &state_key);
            if let Some(submitted) = pending.submitted_draft {
                let input_key =
                    answer_input_id(&pending.agent, &pending.notice_id);
                let dkey = draft_key(&input_key);
                let live_draft = state.with_workspace(|ws| {
                    if let Some(edit) = state.plugin_inputs.get(&input_key) {
                        return edit.text.clone();
                    }
                    if let Some(val) =
                        local_ui_get_raw(state, AGENTS_PLUGIN, &dkey)
                    {
                        return val.as_str().unwrap_or_default().to_owned();
                    }
                    ws.synced
                        .ui_state
                        .of(AGENTS_PLUGIN)
                        .get(&dkey)
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned()
                });
                if live_draft == submitted {
                    state.plugin_inputs.remove(&input_key);
                    local_ui_remove(state, AGENTS_PLUGIN, &dkey);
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
    let key = format!("{PENDING_REQ_PREFIX}{request}");
    let pending: Option<WakePendingUnschedule> = state
        .local_plugin_ui
        .get_mut(WAKES_UI_NAMESPACE)
        .and_then(|map| map.remove(&key))
        .and_then(|value| serde_json::from_value(value).ok());
    let Some(pending) = pending else {
        return;
    };

    let item_key = format!(
        "{PENDING_ITEM_PREFIX}{}\u{1f}{}",
        pending.agent, pending.name
    );
    let current: Option<WakePendingItemState> =
        local_ui_get(state, WAKES_UI_NAMESPACE, &item_key);
    if current.as_ref().map(|item| item.pending_request.as_str())
        != Some(request)
    {
        return;
    }
    local_ui_remove(state, WAKES_UI_NAMESPACE, &item_key);
}

pub(crate) fn submit_direnv_reviewed_decision(
    state: &mut RuneShellState,
    project_id: &str,
    repo: &str,
    content_digest: &str,
    load: bool,
) -> bool {
    if project_id.is_empty() || repo.is_empty() || content_digest.is_empty() {
        return false;
    }
    let decided_key =
        format!("{DIRENV_DECIDED_PREFIX}{project_id}\u{1f}{repo}");
    let already_decided =
        local_ui_get::<Value>(state, DIRENV_UI_NAMESPACE, &decided_key)
            .and_then(|v| {
                v.get("content_digest")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .is_some_and(|d| d == content_digest);
    if already_decided {
        local_ui_remove(state, DIRENV_UI_NAMESPACE, DIRENV_ACTIVE_REVIEW_KEY);
        return false;
    }
    let live_matches = state.with_workspace(|workspace| {
        if workspace
            .active_project_id()
            .is_some_and(|active| active.as_str() != project_id)
        {
            return false;
        }
        workspace.synced.runs.iter().any(|run| {
            run.status.is_live()
                && run.project.as_str() == project_id
                && matches!(
                    read_direnv_run_record(run),
                    Some(DirenvRecord::Asked {
                        repo: ref live_repo,
                        ref envrc,
                    }) if live_repo == repo
                        && envrc_content_digest(project_id, live_repo, envrc)
                            == content_digest
                )
        })
    });
    if !live_matches {
        local_ui_remove(state, DIRENV_UI_NAMESPACE, DIRENV_ACTIVE_REVIEW_KEY);
        return false;
    }
    local_ui_remove(state, DIRENV_UI_NAMESPACE, DIRENV_ACTIVE_REVIEW_KEY);
    local_ui_set(
        state,
        DIRENV_UI_NAMESPACE,
        decided_key,
        &json!({ "content_digest": content_digest, "load": load }),
    );
    emit_plugin_act_with_request(
        state,
        DIRENV_PLUGIN,
        json!({ "act": "decide", "repo": repo, "load": load }),
        Some(Uuid::new_v4().to_string()),
    );
    true
}
