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
        direnv::{DirenvRecord, DirenvStoredSettings},
    },
};
use heiko_ui_state::{
    route::{PROJECT_PARAM, Route},
    workspace::WorkspaceEvent,
};
use rune::Tx;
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

fn opt_str<'a>(value: &'a Value, key: &str) -> Option<Option<&'a str>> {
    match value.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(s)) => Some(Some(s.as_str())),
        _ => None,
    }
}

/// Attempts to handle a direct Luau dispatch payload for the Agents, MCP,
/// Direnv, or Plugin Details domains. Returns `true` if the event belonged to
/// this domain.
pub(super) fn try_apply(
    state: &mut RuneShellState,
    _tx: Option<&mut Tx>,
    value: &Value,
) -> bool {
    apply_inner(state, value).is_some()
}

fn apply_inner(state: &mut RuneShellState, v: &Value) -> Option<()> {
    let kind = v.get("kind")?.as_str()?;
    let s = |k: &str| v.get(k).and_then(Value::as_str);
    let b = |k: &str| v.get(k).and_then(Value::as_bool);
    let u = |k: &str| v.get(k).and_then(Value::as_u64);
    let scope = || {
        v.get("scope").and_then(|val| {
            serde_json::from_value::<st::McpScope>(val.clone()).ok()
        })
    };

    match kind {
        // 1. agents_overview
        "agents_overview_open_chat" => {
            let id = s("id")?;
            if let Some((_, Some(pid), Some(chat), _)) =
                find_overview_agent(state, id)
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
        "agents_overview_open_project" => {
            if let Some((_, Some(pid), _, _)) =
                find_overview_agent(state, s("id")?)
            {
                state.select_workspace_project(&ProjectId::from(pid.as_str()));
            }
        }
        "agents_overview_new_agent" => {
            if state.with_workspace(st::is_overview_route) {
                nav_plugin(
                    state,
                    AGENTS_PLUGIN,
                    AGENTS_NEW_PAGE,
                    BTreeMap::new(),
                );
            }
        }
        "agents_overview_allow_more" => {
            if let Some((agent, _, _, true)) =
                find_overview_agent(state, s("id")?)
            {
                ph::emit_plugin_act(
                    state,
                    AGENTS_PLUGIN,
                    json!({ "act": "allow_more", "agent": agent }),
                );
            }
        }

        // 2. agents_notices
        "agents_notices_set_draft" => {
            let (agent, nid, text) = (s("agent")?, s("notice_id")?, s("text")?);
            if text.len() <= MAX_ANSWER_BYTES {
                let ik = st::answer_input_id(agent, nid);
                let dk = draft_key(&ik);
                ph::plugin_input_set(state, ik, text.to_owned(), false);
                ph::local_ui_set_raw(
                    state,
                    AGENTS_PLUGIN,
                    dk,
                    Value::String(text.to_owned()),
                );
            }
        }
        "agents_notices_answer" => {
            apply_notice_act(
                state,
                s("agent")?,
                s("notice_id")?,
                Some(s("answer")?),
            );
        }
        "agents_notices_dismiss" => {
            apply_notice_act(state, s("agent")?, s("notice_id")?, None);
        }

        // 3. agent_panel
        "agent_panel_open_details" => {
            if state
                .with_workspace(|ws| st::live_panel_run_and_agent(ws).is_some())
            {
                let open = if state.layout.allows_inspector() {
                    state.inspector_open
                } else {
                    state.overlay.is_inspector()
                };
                if !open {
                    state.apply(ShellAction::ToggleInspector);
                }
            }
        }
        "agent_panel_pause"
        | "agent_panel_resume"
        | "agent_panel_allow_more" => {
            apply_agent_panel_act(
                state,
                s("agent")?,
                kind.strip_prefix("agent_panel_")?,
            );
        }

        // 4. agent_wakes
        "agent_wakes_open_full" => {
            apply_wakes_open_full(state, s("project_id")?);
        }
        "agent_wakes_back" => {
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
        "agent_wakes_request_unschedule" => {
            let (agent, name) = (s("agent")?, s("name")?);
            if let Some(revision) = live_wake_row_revision(state, agent, name) {
                ph::local_ui_set(
                    state,
                    st::WAKES_UI_NAMESPACE,
                    st::wake_confirm_key(agent),
                    &st::WakeConfirmState {
                        agent: agent.to_owned(),
                        name: name.to_owned(),
                        revision,
                    },
                );
            }
        }
        "agent_wakes_cancel_confirm" => {
            let agent = state.with_workspace(|ws| {
                st::wakes_active_placement(ws, &ph::read_overview(ws)?)
                    .map(|(_, a, _)| a)
            });
            if let Some(agent) = agent {
                clear_wake_confirm(state, &agent);
            }
        }
        "agent_wakes_confirm_unschedule" => {
            apply_wakes_confirm_unschedule(state, s("agent")?, s("name")?);
        }

        // 5. agent_settings
        "agent_settings_select" => {
            apply_agent_settings_select(state, s("field")?, s("choice_id")?);
        }

        // 6. plugin_details
        "plugin_details_open_package" => {
            let id = s("id")?;
            if let Some((name, dup)) = find_plugin_target(state, id) {
                let mut params = BTreeMap::from([(ENTRY.to_owned(), name)]);
                if dup {
                    params
                        .insert(st::PACKAGE_ID_PARAM.to_owned(), id.to_owned());
                }
                nav_plugin(
                    state,
                    st::LUAU_PLUGINS_MANAGER,
                    st::LUAU_PLUGINS_PAGE,
                    params,
                );
            }
        }
        "plugin_details_back_to_overview" => {
            nav_plugin(
                state,
                st::LUAU_PLUGINS_MANAGER,
                st::LUAU_PLUGINS_PAGE,
                BTreeMap::new(),
            );
        }
        "plugin_details_toggle_test" => {
            let id = s("id")?;
            let mut expanded: BTreeSet<String> = ph::local_ui_get_or_default(
                state,
                st::PLUGIN_DETAILS_UI_NAMESPACE,
                st::PLUGIN_DETAILS_EXPANDED_KEY,
            );
            if !expanded.remove(id) {
                if expanded.len() >= 256 {
                    expanded.clear();
                }
                expanded.insert(id.to_owned());
            }
            ph::local_ui_set(
                state,
                st::PLUGIN_DETAILS_UI_NAMESPACE,
                st::PLUGIN_DETAILS_EXPANDED_KEY,
                &expanded,
            );
        }
        "plugin_details_set_enabled" => {
            let (id, enabled) = (s("id")?, b("enabled")?);
            if let Some((name, _)) = find_plugin_target(state, id) {
                ph::emit_plugin_act(
                    state,
                    st::LUAU_PLUGINS_MANAGER,
                    json!({ "act": "set_enabled", "plugin": name, "enabled": enabled }),
                );
            }
        }
        "plugin_details_fork_built_in" | "plugin_details_revert_built_in" => {
            let act = kind.strip_prefix("plugin_details_")?;
            if let Some((name, _)) = find_plugin_target(state, s("id")?) {
                ph::emit_plugin_act(
                    state,
                    st::LUAU_PLUGINS_MANAGER,
                    json!({ "act": act, "plugin": name }),
                );
            }
        }
        "plugin_details_write_plugin" => {
            state.put_plugin_composer_text("/plugin ".to_owned());
        }

        // 7. mcp_editor
        "mcp_editor_open_add" => {
            let sc = scope()?;
            open_mcp_editor(
                state,
                &sc,
                st::McpEditorMode::Add,
                String::new(),
                String::new(),
            );
        }
        "mcp_editor_open_edit" => {
            apply_mcp_editor_open_edit(state, &scope()?, s("name")?);
        }
        "mcp_editor_request_save" => {
            apply_mcp_editor_request_save(
                state,
                &scope()?,
                u("draft_version")?,
            );
        }
        "mcp_editor_confirm_save" => {
            apply_mcp_editor_submit(
                state,
                &scope()?,
                u("draft_version")?,
                Some(s("request_token")?),
            );
        }
        "mcp_editor_retry_save" => {
            apply_mcp_editor_submit(
                state,
                &scope()?,
                u("draft_version")?,
                None,
            );
        }
        "mcp_editor_cancel" => apply_mcp_editor_cancel(state, &scope()?),

        // 8. mcp_actions
        "mcp_actions_arm_remove" => {
            apply_mcp_actions_arm_remove(state, s("server_id")?, &scope()?);
        }
        "mcp_actions_cancel_remove" => {
            let sc = scope()?;
            if require_mcp_scope(state, &sc, false).is_some() {
                clear_mcp_pending_removal(state, &sc);
            }
        }
        "mcp_actions_confirm_remove" => {
            apply_mcp_actions_confirm_remove(
                state,
                s("server_id")?,
                s("name")?,
                &scope()?,
                s("entry_hash")?,
            );
        }
        "mcp_actions_connect" => {
            let sc = scope()?;
            dispatch_mcp_row_action(
                state,
                &sc,
                s("server_id")?,
                |r| r.can_connect,
                |n| json!({ "act": "reconnect", "project": sc.project(), "server": n }),
            );
        }
        "mcp_actions_authorize" => {
            let sc = scope()?;
            dispatch_mcp_row_action(
                state,
                &sc,
                s("server_id")?,
                |r| r.can_authorize,
                |n| json!({ "act": "sign_in", "project": sc.project(), "server": n }),
            );
        }
        "mcp_actions_toggle_enable" => {
            let (sc, enabled) = (scope()?, b("enabled")?);
            dispatch_mcp_row_action(
                state,
                &sc,
                s("server_id")?,
                |r| r.can_toggle && r.enabled != enabled,
                |n| {
                    json!({
                        "act": "enable",
                        "project": sc.project(),
                        "name": n,
                        "enabled": enabled,
                    })
                },
            );
        }

        // 9. mcp_contributions
        "mcp_contributions_open_servers" => {
            apply_mcp_contrib_open_servers(state, s("project")?);
        }
        "mcp_contributions_approve_pending"
        | "mcp_contributions_defer_pending" => {
            let act = if kind.ends_with("approve_pending") {
                "approve"
            } else {
                "later"
            };
            apply_mcp_contrib_pending(
                state,
                s("project")?,
                s("server")?,
                s("hash")?,
                act,
            );
        }
        "mcp_contributions_reconnect_server"
        | "mcp_contributions_sign_in_server" => {
            apply_mcp_contrib_server(
                state,
                opt_str(v, "project")?,
                s("server")?,
                kind.ends_with("sign_in_server"),
            );
        }

        // 10. direnv_settings
        "direnv_settings_toggle_repo" => {
            apply_direnv_settings_toggle(
                state,
                s("project_id")?,
                s("repo_id")?,
                b("load")?,
                s("content_digest")?,
            );
        }

        // 11. direnv_contributions
        "direnv_contributions_reload" => {
            apply_direnv_contrib_reload(state, s("run_id")?);
        }
        "direnv_contributions_open_review" => {
            apply_direnv_contrib_open_review(
                state,
                s("project_id")?,
                s("repo")?,
                s("content_digest")?,
            );
        }
        "direnv_contributions_toggle_menu_repo" => {
            apply_direnv_contrib_toggle_menu(
                state,
                s("project_id")?,
                s("repo")?,
                b("load")?,
            );
        }

        _ => return None,
    }
    Some(())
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
    let request = Uuid::new_v4().to_string();
    ph::local_ui_set(
        state,
        st::NOTICE_UI_NAMESPACE,
        format!("{PENDING_REQ_PREFIX}{request}"),
        &PendingNotice {
            agent: agent.to_owned(),
            notice_id: notice_id.to_owned(),
            submitted_draft,
        },
    );
    ph::local_ui_set(
        state,
        st::NOTICE_UI_NAMESPACE,
        st::notice_state_key(agent, notice_id),
        &st::NoticeLocalState {
            pending_request: Some(request.clone()),
            error: None,
        },
    );
    ph::emit_plugin_act_with_request(
        state,
        AGENTS_PLUGIN,
        action,
        Some(request),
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
    let request = Uuid::new_v4().to_string();
    ph::local_ui_set(
        state,
        st::WAKES_UI_NAMESPACE,
        format!("{PENDING_REQ_PREFIX}{request}"),
        &WakePendingUnschedule {
            agent: agent.to_owned(),
            name: name.to_owned(),
        },
    );
    ph::local_ui_set(
        state,
        st::WAKES_UI_NAMESPACE,
        st::wake_pending_item_key(agent, name),
        &st::WakePendingItemState {
            pending_request: request.clone(),
        },
    );
    ph::emit_plugin_act_with_request(
        state,
        AGENTS_PLUGIN,
        json!({ "act": "unschedule", "agent": agent, "name": name }),
        Some(request),
    );
}

// ---------------------------------------------------------------------------
// 5. agent_settings
// ---------------------------------------------------------------------------

fn apply_agent_settings_select(
    state: &mut RuneShellState,
    field: &str,
    choice_id: &str,
) {
    let payload = state.with_workspace(|ws| {
        let params = st::plugin_route_params(
            ws,
            AGENTS_PLUGIN,
            st::AGENTS_SETTINGS_PAGE,
        )?;
        let scope_project = st::non_empty_param(params, PROJECT_PARAM);
        let (stored, raw_settings, error) =
            ph::catalog_settings_in::<AgentStoredSettings>(
                ws,
                AGENTS_PLUGIN,
                scope_project.as_deref(),
                "Stored agent settings could not be read; showing defaults.",
            );
        let (models, _) = st::agent_settings_models(
            ph::catalog_plugin_data_raw(ws, AGENTS_PLUGIN),
        );

        let encoded = match field {
            "model" => models
                .iter()
                .any(|m| m == choice_id)
                .then(|| Value::String(choice_id.to_owned()))?,
            "effort" => st::EFFORTS
                .contains(&choice_id)
                .then(|| Value::String(choice_id.to_owned()))?,
            "daily_cap" => {
                let cap = choice_id.parse::<u64>().ok()?;
                st::CAPS.contains(&cap).then(|| Value::from(cap))?
            }
            "window_secs" => {
                let secs = choice_id.parse::<u64>().ok()?;
                st::WINDOWS
                    .iter()
                    .any(|(s, _)| *s == secs)
                    .then(|| Value::from(secs))?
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

    if let Some((project, settings)) = payload {
        state
            .pending_workspace_events
            .push(WorkspaceEvent::PluginSettings {
                plugin: AGENTS_PLUGIN.to_owned(),
                project,
                settings: Some(settings),
            });
    }
}

// ---------------------------------------------------------------------------
// 6. plugin_details
// ---------------------------------------------------------------------------

fn find_plugin_target(
    state: &RuneShellState,
    id: &str,
) -> Option<(String, bool)> {
    state.with_workspace(|ws| {
        let entries =
            ph::catalog_plugin_data_raw(ws, st::LUAU_PLUGINS_MANAGER)?
                .get("plugins")?
                .as_array()?;
        let entry = entries.iter().find(|e| st::plugin_entry_id(e) == id)?;
        let name = entry.get("name")?.as_str()?.trim();
        if name.is_empty() {
            return None;
        }
        let dup = entries
            .iter()
            .filter(|e| e.get("name").and_then(Value::as_str) == Some(name))
            .count()
            > 1;
        Some((name.to_owned(), dup))
    })
}

// ---------------------------------------------------------------------------
// 7. mcp_editor
// ---------------------------------------------------------------------------

fn require_mcp_scope(
    state: &RuneShellState,
    scope: &st::McpScope,
    require_online: bool,
) -> Option<String> {
    if require_online && state.remote_connection() == Some(false) {
        return None;
    }
    state.with_workspace(|ws| {
        let live =
            st::McpScope::from_project(st::mcp_route_project(state, ws)?);
        (&live == scope).then(|| ws.replica().to_string())
    })
}

fn load_mcp_scoped(
    state: &RuneShellState,
    scope: &st::McpScope,
) -> st::McpScopedEditorState {
    ph::local_ui_get_or_default(
        state,
        st::MCP_PLUGIN,
        &st::mcp_editor_state_key(scope),
    )
}

fn store_mcp_scoped(
    state: &mut RuneShellState,
    scope: &st::McpScope,
    scoped: &st::McpScopedEditorState,
) {
    ph::local_ui_set(
        state,
        st::MCP_PLUGIN,
        st::mcp_editor_state_key(scope),
        scoped,
    );
}

fn clear_mcp_validation(scoped: &mut st::McpScopedEditorState) {
    scoped.validation = st::McpValidationState::Unchecked;
    scoped.validation_error = None;
    scoped.request_token = None;
}

fn reset_mcp_draft(
    scoped: &mut st::McpScopedEditorState,
    mode: Option<st::McpEditorMode>,
    initial_digest: String,
) {
    scoped.mode = mode;
    scoped.draft_version = scoped.draft_version.saturating_add(1);
    scoped.initial_digest = initial_digest;
    clear_mcp_validation(scoped);
    if !matches!(scoped.phase, st::McpSavePhase::Saving { .. }) {
        scoped.phase = st::McpSavePhase::Idle;
    }
}

fn set_mcp_invalid(scoped: &mut st::McpScopedEditorState, message: String) {
    scoped.validation = st::McpValidationState::Invalid {
        message: message.clone(),
    };
    scoped.validation_error = Some(message);
    scoped.phase = st::McpSavePhase::Idle;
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
    const MARKERS: [&str; 12] = [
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
    if MARKERS.iter().any(|m| lower.contains(m)) {
        return "Server configuration error (credential details redacted)."
            .to_owned();
    }
    let mut out = trimmed.to_owned();
    if out.len() > 240 {
        out.truncate(out.floor_char_boundary(240));
    }
    out
}

fn validate_live_mcp_draft(
    state: &RuneShellState,
    scope: &st::McpScope,
    mode: &st::McpEditorMode,
) -> Result<(String, Value), String> {
    let raw_name = ph::plugin_input_text(state, &st::mcp_name_input_key(scope));
    let raw_entry =
        ph::plugin_input_text(state, &st::mcp_entry_input_key(scope));
    let user_names: BTreeSet<String> = state.with_workspace(|ws| {
        let mut names = BTreeSet::new();
        if let Some(data) =
            st::mcp_scoped_plugin_data(state, ws, scope.project())
        {
            if let Some(list) = data["user_names"].as_array() {
                names.extend(
                    list.iter().filter_map(Value::as_str).map(str::to_owned),
                );
            }
            if let Some(servers) = data["servers"].as_array() {
                names.extend(
                    servers
                        .iter()
                        .filter(|r| r["defined"].as_str() == Some("user"))
                        .filter_map(|r| r["name"].as_str())
                        .map(str::to_owned),
                );
            }
        }
        names
    });

    let name = match mode {
        st::McpEditorMode::Add => raw_name.trim().to_owned(),
        st::McpEditorMode::Edit { name } => name.trim().to_owned(),
    };
    if !st::valid_server_name(&name) {
        return Err(redact_validation_error(
            "Server name must use letters, digits, '-' or '_'.",
        ));
    }
    if matches!(mode, st::McpEditorMode::Add) && user_names.contains(&name) {
        return Err(redact_validation_error(&format!(
            "Your file mcp.json already has a server named `{name}`: edit it there, or pick another name."
        )));
    }
    let parsed: Value = serde_json::from_str(&raw_entry).map_err(|err| {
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
    for key in ["headers", "env"] {
        if let Some(section) = obj.get(key)
            && !section
                .as_object()
                .is_some_and(|m| m.values().all(Value::is_string))
        {
            return Err(redact_validation_error(
                "Headers and environment entries must be JSON objects of strings.",
            ));
        }
    }
    Ok((name, parsed))
}

fn open_mcp_editor(
    state: &mut RuneShellState,
    scope: &st::McpScope,
    mode: st::McpEditorMode,
    name: String,
    entry: String,
) {
    if require_mcp_scope(state, scope, false).is_none() {
        return;
    }
    let mut scoped = load_mcp_scoped(state, scope);
    if scoped.mode.is_some() {
        return;
    }
    let initial = digest((name.as_str(), entry.as_str()));
    reset_mcp_draft(&mut scoped, Some(mode), initial);
    ph::plugin_input_set(state, st::mcp_name_input_key(scope), name, false);
    ph::plugin_input_set(state, st::mcp_entry_input_key(scope), entry, true);
    store_mcp_scoped(state, scope, &scoped);
}

fn apply_mcp_editor_open_edit(
    state: &mut RuneShellState,
    scope: &st::McpScope,
    name: &str,
) {
    if !st::valid_server_name(name) {
        return;
    }
    let entry = state.with_workspace(|ws| {
        let data = st::mcp_scoped_plugin_data(state, ws, scope.project())?;
        let row = data["servers"].as_array()?.iter().find(|r| {
            r["defined"].as_str() == Some("settings")
                && r["name"].as_str() == Some(name)
        })?;
        serde_json::to_string_pretty(row.get("entry").filter(|v| !v.is_null())?)
            .ok()
    });
    if let Some(entry) = entry {
        open_mcp_editor(
            state,
            scope,
            st::McpEditorMode::Edit {
                name: name.to_owned(),
            },
            name.to_owned(),
            entry,
        );
    }
}

fn apply_mcp_editor_request_save(
    state: &mut RuneShellState,
    scope: &st::McpScope,
    draft_version: u64,
) {
    if require_mcp_scope(state, scope, true).is_none() {
        return;
    }
    let mut scoped = load_mcp_scoped(state, scope);
    let Some(mode) = scoped.mode.clone() else {
        return;
    };
    if scoped.draft_version != draft_version
        || matches!(scoped.phase, st::McpSavePhase::Saving { .. })
    {
        return;
    }
    match validate_live_mcp_draft(state, scope, &mode) {
        Ok(_) => {
            scoped.validation = st::McpValidationState::Valid;
            scoped.validation_error = None;
            scoped.phase = st::McpSavePhase::Confirming;
            scoped.request_token = Some(Uuid::new_v4().to_string());
        }
        Err(message) => set_mcp_invalid(&mut scoped, message),
    }
    store_mcp_scoped(state, scope, &scoped);
}

fn apply_mcp_editor_submit(
    state: &mut RuneShellState,
    scope: &st::McpScope,
    draft_version: u64,
    expected_token: Option<&str>,
) {
    let Some(window_id) = require_mcp_scope(state, scope, true) else {
        return;
    };
    let mut scoped = load_mcp_scoped(state, scope);
    let Some(mode) = scoped.mode.clone() else {
        return;
    };
    let phase_ok = match expected_token {
        Some(token) => {
            matches!(scoped.phase, st::McpSavePhase::Confirming)
                && scoped.request_token.as_deref() == Some(token)
        }
        None => matches!(scoped.phase, st::McpSavePhase::Rejected { .. }),
    };
    if scoped.draft_version != draft_version
        || !phase_ok
        || scoped.pending_save.is_some()
    {
        return;
    }
    match validate_live_mcp_draft(state, scope, &mode) {
        Ok((name, entry)) => {
            let request_id = Uuid::new_v4().to_string();
            let submitted_version = scoped.draft_version;
            let act = match mode {
                st::McpEditorMode::Add => "add",
                st::McpEditorMode::Edit { .. } => "edit",
            };
            scoped.validation = st::McpValidationState::Valid;
            scoped.validation_error = None;
            scoped.request_token = None;
            scoped.phase = st::McpSavePhase::Saving {
                request_id: request_id.clone(),
                submitted_version,
            };
            scoped.pending_save = Some(st::McpPendingSave {
                window_id,
                scope: scope.clone(),
                request_id: request_id.clone(),
                submitted_version,
                abandoned: false,
            });
            ph::emit_plugin_act_with_request(
                state,
                st::MCP_PLUGIN,
                json!({ "act": act, "name": name, "entry": entry }),
                Some(request_id),
            );
        }
        Err(message) => set_mcp_invalid(&mut scoped, message),
    }
    store_mcp_scoped(state, scope, &scoped);
}

fn apply_mcp_editor_cancel(state: &mut RuneShellState, scope: &st::McpScope) {
    if require_mcp_scope(state, scope, false).is_none() {
        return;
    }
    let mut scoped = load_mcp_scoped(state, scope);
    if let Some(pending) = scoped.pending_save.as_mut() {
        pending.abandoned = true;
    }
    state.plugin_inputs.remove(&st::mcp_name_input_key(scope));
    state.plugin_inputs.remove(&st::mcp_entry_input_key(scope));
    reset_mcp_draft(&mut scoped, None, String::new());
    store_mcp_scoped(state, scope, &scoped);
}

// ---------------------------------------------------------------------------
// 8. mcp_actions
// ---------------------------------------------------------------------------

fn clear_mcp_pending_removal(state: &mut RuneShellState, scope: &st::McpScope) {
    ph::local_ui_remove(
        state,
        st::MCP_PLUGIN,
        &st::mcp_removal_transient_key(scope),
    );
}

fn dispatch_mcp_row_action(
    state: &mut RuneShellState,
    scope: &st::McpScope,
    server_id: &str,
    predicate: impl Fn(&st::McpRowCaps) -> bool,
    build_action: impl FnOnce(String) -> Value,
) {
    if require_mcp_scope(state, scope, true).is_none() {
        return;
    }
    let name = state.with_workspace(|ws| {
        st::mcp_action_rows(state, ws, scope, false)
            .into_iter()
            .find(|r| {
                r.server_id == server_id && r.scope == *scope && predicate(r)
            })
            .map(|r| r.name)
    });
    if let Some(name) = name {
        ph::emit_plugin_act(state, st::MCP_PLUGIN, build_action(name));
    }
}

fn apply_mcp_actions_arm_remove(
    state: &mut RuneShellState,
    server_id: &str,
    scope: &st::McpScope,
) {
    if require_mcp_scope(state, scope, true).is_none() {
        return;
    }
    let pending = state.with_workspace(|ws| {
        let rows = st::mcp_action_rows(state, ws, scope, false);
        let row = rows.iter().find(|r| {
            r.server_id == server_id
                && r.scope == *scope
                && r.can_remove
                && st::is_valid_entry_hash(&r.entry_hash)
        })?;
        Some(st::McpPendingRemoval {
            server_id: row.server_id.clone(),
            name: row.name.clone(),
            scope: scope.clone(),
            entry_hash: row.entry_hash.clone(),
            revision: digest((scope, false, &rows)),
        })
    });
    if let Some(pending) = pending {
        ph::local_ui_set(
            state,
            st::MCP_PLUGIN,
            st::mcp_removal_transient_key(scope),
            &pending,
        );
    }
}

fn apply_mcp_actions_confirm_remove(
    state: &mut RuneShellState,
    server_id: &str,
    name: &str,
    scope: &st::McpScope,
    entry_hash: &str,
) {
    if require_mcp_scope(state, scope, false).is_none() {
        return;
    }
    clear_mcp_pending_removal(state, scope);
    if state.remote_connection() == Some(false)
        || !st::is_valid_entry_hash(entry_hash)
    {
        return;
    }
    let matches = state.with_workspace(|ws| {
        st::mcp_action_rows(state, ws, scope, false)
            .iter()
            .any(|r| {
                r.server_id == server_id
                    && r.name == name
                    && r.scope == *scope
                    && r.can_remove
                    && r.entry_hash == entry_hash
            })
    });
    if matches {
        ph::emit_plugin_act(
            state,
            st::MCP_PLUGIN,
            json!({ "act": "remove", "name": name, "expected": entry_hash }),
        );
    }
}

// ---------------------------------------------------------------------------
// 9. mcp_contributions
// ---------------------------------------------------------------------------

fn mcp_contrib_allowed(state: &RuneShellState) -> bool {
    !state.with_workspace(|ws| {
        crate::plugins::is_plugin_disabled(&ws.synced.catalog, st::MCP_PLUGIN)
    })
}

fn apply_mcp_contrib_open_servers(state: &mut RuneShellState, project: &str) {
    if mcp_contrib_allowed(state)
        && !project.is_empty()
        && state.with_workspace(|ws| {
            ws.synced
                .catalog
                .listed_projects()
                .any(|r| r.id.as_str() == project)
        })
    {
        state.navigate_workspace(Route::Plugin {
            plugin: st::MCP_PLUGIN.to_owned(),
            page: st::MCP_SERVERS_PAGE.to_owned(),
            params: BTreeMap::from([(
                "project".to_owned(),
                project.to_owned(),
            )]),
        });
    }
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
        || !st::valid_server_name(server)
        || hash.is_empty()
    {
        return;
    }
    let ok = state.with_workspace(|ws| {
        ws.synced
            .catalog
            .listed_projects()
            .find(|p| p.id.as_str() == project)?
            .plugins
            .get(st::MCP_PLUGIN)?
            .json()["pending"]
            .as_array()?
            .iter()
            .any(|item| {
                item["later"].as_bool() != Some(true)
                    && item["name"].as_str() == Some(server)
                    && item["hash"].as_str() == Some(hash)
            })
            .then_some(())
    });
    if ok.is_some() {
        ph::emit_plugin_act(
            state,
            st::MCP_PLUGIN,
            json!({
                "act": act,
                "project": project,
                "server": server,
                "hash": hash,
            }),
        );
    }
}

fn apply_mcp_contrib_server(
    state: &mut RuneShellState,
    project: Option<&str>,
    server: &str,
    sign_in: bool,
) {
    if !mcp_contrib_allowed(state)
        || state.remote_connection() == Some(false)
        || !st::valid_server_name(server)
    {
        return;
    }
    let ok = state.with_workspace(|ws| {
        let raw = match project {
            Some(pid) => ws
                .synced
                .catalog
                .listed_projects()
                .find(|p| p.id.as_str() == pid)?
                .plugins
                .get(st::MCP_PLUGIN)?
                .json(),
            None => ws.synced.catalog.plugin_data.get(st::MCP_PLUGIN)?.json(),
        };
        raw["servers"]
            .as_array()?
            .iter()
            .any(|row| {
                row["name"].as_str() == Some(server)
                    && row["enabled"].as_bool() == Some(true)
                    && (!sign_in
                        || (row["state"].as_str() == Some("needs-auth")
                            && row.get("auth").is_some_and(|v| !v.is_null())))
            })
            .then_some(())
    });
    if ok.is_some() {
        ph::emit_plugin_act(
            state,
            st::MCP_PLUGIN,
            json!({
                "act": if sign_in { "sign_in" } else { "reconnect" },
                "project": project,
                "server": server,
            }),
        );
    }
}

// ---------------------------------------------------------------------------
// 10 & 11. direnv_settings & direnv_contributions
// ---------------------------------------------------------------------------

fn apply_direnv_settings_toggle(
    state: &mut RuneShellState,
    project_id: &str,
    repo_id: &str,
    load: bool,
    content_digest: &str,
) {
    let valid = state.with_workspace(|ws| {
        let Some(params) = st::plugin_route_params(
            ws,
            st::DIRENV_PLUGIN,
            st::DIRENV_SETTINGS_PAGE,
        ) else {
            return false;
        };
        let scope = st::non_empty_param(params, PROJECT_PARAM);
        if scope.as_deref().is_some_and(|s| s != project_id) {
            return false;
        }
        let (available, rows, _) =
            st::direnv_settings_rows(ws, scope.as_deref(), None);
        available
            && rows.iter().any(|r| {
                r.project_id == project_id
                    && r.repo_id == repo_id
                    && r.content_digest == content_digest
                    && load == !r.enabled
            })
    });
    if valid {
        ph::emit_plugin_act(
            state,
            st::DIRENV_PLUGIN,
            json!({ "act": "decide", "repo": repo_id, "load": load }),
        );
    }
}

fn apply_direnv_contrib_reload(state: &mut RuneShellState, run_id: &str) {
    let valid = state.with_workspace(|ws| {
        matches!(ws.route(), Route::Run(active) if active.0.as_ref() == run_id
            && ws.synced.runs.iter().find(|r| r.id == *active)
                .and_then(st::read_direnv_run_record)
                .is_some_and(|rec| matches!(rec, DirenvRecord::Failed { .. })))
    });
    if valid {
        ph::emit_plugin_act_with_request(
            state,
            st::DIRENV_PLUGIN,
            json!({ "act": "reload", "run": run_id }),
            Some(Uuid::new_v4().to_string()),
        );
    }
}

fn apply_direnv_contrib_open_review(
    state: &mut RuneShellState,
    project_id: &str,
    repo: &str,
    content_digest: &str,
) {
    if !project_id.is_empty()
        && !repo.is_empty()
        && !content_digest.is_empty()
        && state.with_workspace(|ws| {
            st::direnv_live_asked_matches(ws, project_id, repo, content_digest)
        })
    {
        ph::local_ui_set(
            state,
            st::DIRENV_UI_NAMESPACE,
            st::DIRENV_ACTIVE_REVIEW_KEY,
            &st::DirenvActiveReview {
                project_id: project_id.to_owned(),
                repo: repo.to_owned(),
                content_digest: content_digest.to_owned(),
            },
        );
    }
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
            .is_none_or(|a| a.as_str() != project_id)
        {
            return false;
        }
        let Some(data) = st::read_direnv_project_data(ws, project_id) else {
            return false;
        };
        if !data.direnv || !data.envrc.iter().any(|r| r == repo) {
            return false;
        }
        let settings: DirenvStoredSettings =
            ph::catalog_settings_or_default(ws, st::DIRENV_PLUGIN, None);
        load == !(settings.repos.get(repo) == Some(&true))
    });
    if !valid {
        return;
    }
    ph::local_ui_remove(
        state,
        st::DIRENV_UI_NAMESPACE,
        &st::direnv_decided_key(project_id, repo),
    );
    ph::emit_plugin_act_with_request(
        state,
        st::DIRENV_PLUGIN,
        json!({ "act": "decide", "repo": repo, "load": load }),
        Some(Uuid::new_v4().to_string()),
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

pub(crate) fn bump_mcp_draft_version(
    state: &mut RuneShellState,
    scope: &st::McpScope,
) {
    let mut scoped = load_mcp_scoped(state, scope);
    if scoped.mode.is_none() {
        return;
    }
    scoped.draft_version = scoped.draft_version.saturating_add(1);
    clear_mcp_validation(&mut scoped);
    if matches!(
        scoped.phase,
        st::McpSavePhase::Rejected { .. } | st::McpSavePhase::Saved
    ) {
        scoped.phase = st::McpSavePhase::Idle;
    }
    store_mcp_scoped(state, scope, &scoped);
}

pub(crate) fn finish_mcp_save(
    state: &mut RuneShellState,
    plugin: &str,
    request: &str,
    error: Option<&str>,
) -> bool {
    if plugin != st::MCP_PLUGIN || request.is_empty() {
        return false;
    }
    let window_id = state.with_workspace(|ws| ws.replica().to_string());
    let found = state.local_plugin_ui.get(st::MCP_PLUGIN).and_then(|map| {
        map.iter().find_map(|(key, value)| {
            if !key.starts_with("client-mcp-editor.") {
                return None;
            }
            let scoped = serde_json::from_value::<st::McpScopedEditorState>(
                value.clone(),
            )
            .ok()?;
            (scoped.pending_save.as_ref()?.request_id == request)
                .then(|| (key.clone(), scoped))
        })
    });
    let Some((key, mut scoped)) = found else {
        return false;
    };
    let Some(pending) = scoped.pending_save.take() else {
        return false;
    };
    let scope = pending.scope.clone();
    let exact_match = !pending.abandoned
        && pending.window_id == window_id
        && pending.request_id == request
        && pending.submitted_version == scoped.draft_version;

    if exact_match {
        match error {
            Some(err) => {
                scoped.phase = st::McpSavePhase::Rejected {
                    message: redact_validation_error(err),
                };
            }
            None => {
                state.plugin_inputs.remove(&st::mcp_name_input_key(&scope));
                state.plugin_inputs.remove(&st::mcp_entry_input_key(&scope));
                scoped.mode = None;
                scoped.phase = st::McpSavePhase::Saved;
                clear_mcp_validation(&mut scoped);
                scoped.initial_digest.clear();
            }
        }
    } else if matches!(
        &scoped.phase,
        st::McpSavePhase::Saving { request_id, .. } if request_id == request
    ) {
        scoped.phase = st::McpSavePhase::Idle;
    }

    ph::local_ui_set(state, st::MCP_PLUGIN, key, &scoped);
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
    if st::is_direnv_decided(state, project_id, repo, content_digest)
        || !state.with_workspace(|ws| {
            st::direnv_live_asked_matches(ws, project_id, repo, content_digest)
        })
    {
        ph::local_ui_remove(
            state,
            st::DIRENV_UI_NAMESPACE,
            st::DIRENV_ACTIVE_REVIEW_KEY,
        );
        return false;
    }
    ph::local_ui_remove(
        state,
        st::DIRENV_UI_NAMESPACE,
        st::DIRENV_ACTIVE_REVIEW_KEY,
    );
    ph::local_ui_set(
        state,
        st::DIRENV_UI_NAMESPACE,
        st::direnv_decided_key(project_id, repo),
        &st::DirenvDecidedRecord {
            content_digest: content_digest.to_owned(),
            load,
        },
    );
    ph::emit_plugin_act_with_request(
        state,
        st::DIRENV_PLUGIN,
        json!({ "act": "decide", "repo": repo, "load": load }),
        Some(Uuid::new_v4().to_string()),
    );
    true
}
