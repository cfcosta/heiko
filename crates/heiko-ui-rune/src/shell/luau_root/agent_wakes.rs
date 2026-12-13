//! Bounded host projection and identity-bound cancellation dispatch for agent
//! wake triggers and scheduled items (issue #363).
//!
//! A single read from `heiko-agents`'s catalog `Overview` serves both the
//! inspector preview (`PANEL_ROOM`) and the full `section=wakes` page
//! (`PAGE_ROOM`), re-verifying exact `(agent, name, revision)` before
//! dispatching `Act::Unschedule { agent, name }`.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::{
    agent_wakes::{
        Action,
        Binding,
        DEFAULT_PREVIEW_LIMIT,
        MAX_SCHEDULED,
        MAX_TRIGGERS,
        Placement,
        ScheduledRow,
        TriggerRow,
        View,
    },
    operation::OperationId,
};
use heiko_ui_state::{
    route::Route,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{canonical_digest as digest, display_capped as display};
use crate::state::RuneShellState;

const PLUGIN: &str = "heiko-agents";
const OVERVIEW_PAGE: &str = "agents";
const SECTION_PARAM: &str = "section";
const WAKES_SECTION: &str = "wakes";
const WAKES_UI_NAMESPACE: &str = "heiko-agents-wakes";
const CONFIRM_PREFIX: &str = "confirm:";
const PENDING_REQ_PREFIX: &str = "pending_req:";
const PENDING_ITEM_PREFIX: &str = "pending_item:";

/// Label character budget in the narrow inspector preview (`heiko-agents` `PANEL_ROOM`).
const PANEL_ROOM: usize = 22;

/// Label character budget on the full wakes page (`heiko-agents` `PAGE_ROOM`).
const PAGE_ROOM: usize = 96;

/// Lightweight deserialization of `heiko-agents`'s catalog `plugin_data`.
/// Intentionally omits `secrets` so private key material is never projected.
#[derive(Debug, Default, Deserialize)]
struct OverviewData {
    #[serde(default)]
    agents: Vec<AgentData>,
}

#[derive(Debug, Deserialize)]
struct AgentData {
    name: String,
    #[serde(default)]
    chat: Option<String>,
    #[serde(default)]
    triggers: Vec<TriggerData>,
    #[serde(default)]
    scheduled: Vec<ScheduledData>,
}

#[derive(Debug, Deserialize)]
struct TriggerData {
    name: String,
    kind: TriggerKindData,
    #[serde(default)]
    last: Option<i64>,
    #[serde(default)]
    next: Option<i64>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    live: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum TriggerKindData {
    Schedule {
        #[serde(default)]
        every: Option<String>,
        #[serde(default)]
        at: Option<String>,
        #[serde(default)]
        days: Vec<String>,
    },
    Command {
        command: String,
        #[serde(default)]
        hint: Option<String>,
    },
    Poll {
        source: String,
        every: String,
    },
    Stream {
        url: String,
    },
    Mcp {
        server: String,
        uri: String,
    },
    Message,
}

#[derive(Debug, Deserialize)]
struct ScheduledData {
    name: String,
    #[serde(default)]
    note: String,
    when: WhenData,
    next: i64,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum WhenData {
    Once {
        #[serde(default)]
        #[allow(dead_code)]
        at: i64,
    },
    Every {
        every: String,
    },
    Daily {
        at: String,
        #[serde(default)]
        days: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ConfirmState {
    agent: String,
    name: String,
    revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct PendingUnschedule {
    agent: String,
    name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct PendingItemState {
    pending_request: String,
}

fn confirm_key(agent: &str) -> String {
    format!("{CONFIRM_PREFIX}{agent}")
}

fn pending_req_key(request: &str) -> String {
    format!("{PENDING_REQ_PREFIX}{request}")
}

fn pending_item_key(agent: &str, name: &str) -> String {
    format!("{PENDING_ITEM_PREFIX}{agent}\u{1f}{name}")
}

fn read_confirm(state: &RuneShellState, agent: &str) -> Option<ConfirmState> {
    state
        .local_plugin_ui
        .get(WAKES_UI_NAMESPACE)
        .and_then(|map| map.get(&confirm_key(agent)))
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}

fn write_confirm(state: &mut RuneShellState, confirm: &ConfirmState) {
    if let Ok(value) = serde_json::to_value(confirm) {
        state
            .local_plugin_ui
            .entry(WAKES_UI_NAMESPACE)
            .or_default()
            .insert(confirm_key(&confirm.agent), value);
    }
}

fn clear_confirm(state: &mut RuneShellState, agent: &str) {
    if let Some(map) = state.local_plugin_ui.get_mut(WAKES_UI_NAMESPACE) {
        map.remove(&confirm_key(agent));
    }
}

fn read_pending_item(
    state: &RuneShellState,
    agent: &str,
    name: &str,
) -> Option<PendingItemState> {
    state
        .local_plugin_ui
        .get(WAKES_UI_NAMESPACE)
        .and_then(|map| map.get(&pending_item_key(agent, name)))
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}

fn write_pending_item(
    state: &mut RuneShellState,
    agent: &str,
    name: &str,
    pending: &PendingItemState,
) {
    if let Ok(value) = serde_json::to_value(pending) {
        state
            .local_plugin_ui
            .entry(WAKES_UI_NAMESPACE)
            .or_default()
            .insert(pending_item_key(agent, name), value);
    }
}

fn remove_pending_item(state: &mut RuneShellState, agent: &str, name: &str) {
    if let Some(map) = state.local_plugin_ui.get_mut(WAKES_UI_NAMESPACE) {
        map.remove(&pending_item_key(agent, name));
    }
}

fn read_overview(workspace: &HeadlessWorkspace) -> Option<OverviewData> {
    let raw = workspace.synced.catalog.plugin_data.get(PLUGIN)?;
    serde_json::from_value(raw.json().clone()).ok()
}

fn agent_of_project(
    workspace: &HeadlessWorkspace,
    project_id: &str,
) -> Option<String> {
    workspace
        .synced
        .catalog
        .projects
        .iter()
        .find(|project| project.id.as_str() == project_id)
        .and_then(|project| project.plugins.get(PLUGIN))
        .and_then(|value| value.json().get("agent"))
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .map(str::to_owned)
}

fn find_agent_project(
    workspace: &HeadlessWorkspace,
    agent_name: &str,
) -> Option<String> {
    workspace
        .synced
        .catalog
        .projects
        .iter()
        .find(|project| {
            !project.hidden
                && project
                    .plugins
                    .get(PLUGIN)
                    .and_then(|value| value.json().get("agent"))
                    .and_then(Value::as_str)
                    == Some(agent_name)
        })
        .map(|project| project.id.as_str().to_owned())
}

fn active_placement(
    workspace: &HeadlessWorkspace,
    overview: &OverviewData,
) -> Option<(Placement, String, String)> {
    match workspace.route() {
        Route::Plugin {
            plugin,
            page,
            params,
        } if plugin == PLUGIN
            && page == OVERVIEW_PAGE
            && params.get(SECTION_PARAM).map(String::as_str)
                == Some(WAKES_SECTION) =>
        {
            let project_id = params.get("project")?.as_str();
            let agent_name = agent_of_project(workspace, project_id)?;
            overview
                .agents
                .iter()
                .any(|agent| agent.name == agent_name)
                .then(|| {
                    (Placement::FullPage, agent_name, project_id.to_owned())
                })
        }
        Route::Run(run_id) => {
            let run_str = run_id.0.as_ref();
            if let Some(agent) = overview
                .agents
                .iter()
                .find(|agent| agent.chat.as_deref() == Some(run_str))
            {
                let project_id = workspace
                    .synced
                    .runs
                    .iter()
                    .find(|run| run.id == *run_id)
                    .map(|run| run.project.as_str().to_owned())
                    .or_else(|| find_agent_project(workspace, &agent.name))
                    .unwrap_or_default();
                return Some((
                    Placement::InspectorPreview,
                    agent.name.clone(),
                    project_id,
                ));
            }
            let run =
                workspace.synced.runs.iter().find(|run| run.id == *run_id)?;
            let project_id = run.project.as_str();
            let agent_name = agent_of_project(workspace, project_id)?;
            overview
                .agents
                .iter()
                .any(|agent| agent.name == agent_name)
                .then(|| {
                    (
                        Placement::InspectorPreview,
                        agent_name,
                        project_id.to_owned(),
                    )
                })
        }
        _ => None,
    }
}

fn trigger_kind_label(kind: &TriggerKindData) -> &'static str {
    match kind {
        TriggerKindData::Schedule { .. } => "schedule",
        TriggerKindData::Command { .. } => "command",
        TriggerKindData::Poll { .. } => "poll",
        TriggerKindData::Stream { .. } => "stream",
        TriggerKindData::Mcp { .. } => "mcp",
        TriggerKindData::Message => "message",
    }
}

fn trigger_label(kind: &TriggerKindData) -> String {
    match kind {
        TriggerKindData::Schedule { every, at, days } => {
            let when = match (every, at) {
                (Some(every), _) => format!("every {every}"),
                (None, Some(at)) => at.clone(),
                (None, None) => "on a schedule".to_owned(),
            };
            if days.is_empty() {
                when
            } else {
                format!("{when} {}", days.join(" "))
            }
        }
        TriggerKindData::Command { command, hint } => match hint {
            Some(hint) if !hint.is_empty() => format!("/{command} {hint}"),
            _ => format!("/{command}"),
        },
        TriggerKindData::Poll { source, every } => {
            format!("{source} every {every}")
        }
        TriggerKindData::Stream { url } => url.clone(),
        TriggerKindData::Mcp { server, uri } => format!("{server} {uri}"),
        TriggerKindData::Message => "messages from agents".to_owned(),
    }
}

fn trigger_connection(trigger: &TriggerData) -> Option<&'static str> {
    let watch = matches!(trigger.kind, TriggerKindData::Mcp { .. });
    trigger.live.map(|open| match (watch, open) {
        (false, true) => "open",
        (false, false) => "closed",
        (true, true) => "watching",
        (true, false) => "not watching",
    })
}

fn when_label(when: &WhenData) -> String {
    match when {
        WhenData::Once { .. } => "once".to_owned(),
        WhenData::Every { every } => format!("every {every}"),
        WhenData::Daily { at, days } if days.is_empty() => at.clone(),
        WhenData::Daily { at, days } => format!("{at} {}", days.join(" ")),
    }
}

fn scheduled_note(scheduled: &ScheduledData) -> Option<String> {
    let repeats = !matches!(scheduled.when, WhenData::Once { .. });
    let text = match (repeats, scheduled.note.trim().is_empty()) {
        (true, true) => when_label(&scheduled.when),
        (true, false) => {
            format!("{} · {}", when_label(&scheduled.when), scheduled.note)
        }
        (false, true) => String::new(),
        (false, false) => scheduled.note.clone(),
    };
    (!text.is_empty()).then_some(text)
}

fn clipped(text: &str, room: usize) -> String {
    let clean = display(text, room.saturating_mul(4));
    if clean.chars().count() <= room {
        return clean;
    }
    let mut cut: String = clean.chars().take(room.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// Records the host's completion or rejection for a tracked unschedule request.
///
/// Correlates strictly by `request` ID so duplicate or stale completions are
/// ignored without affecting other agents or schedules. On rejection, the
/// pending flag clears and the scheduled item remains visible.
pub(crate) fn finish_action(
    state: &mut RuneShellState,
    plugin: &str,
    request: &str,
    _error: Option<&str>,
) {
    if plugin != PLUGIN || request.is_empty() {
        return;
    }
    let key = pending_req_key(request);
    let pending: Option<PendingUnschedule> = state
        .local_plugin_ui
        .get_mut(WAKES_UI_NAMESPACE)
        .and_then(|map| map.remove(&key))
        .and_then(|value| serde_json::from_value(value).ok());
    let Some(pending) = pending else {
        return;
    };

    let current = read_pending_item(state, &pending.agent, &pending.name);
    if current.as_ref().map(|item| item.pending_request.as_str())
        != Some(request)
    {
        return;
    }
    remove_pending_item(state, &pending.agent, &pending.name);
}

#[derive(PartialEq)]
pub(super) struct AgentWakes {
    pub(super) view: View,
}

impl AgentWakes {
    pub(super) fn capture(state: &RuneShellState) -> Option<Self> {
        let view = state.with_workspace(|workspace| {
            let overview = read_overview(workspace)?;
            let (placement, agent_name, project_id) =
                active_placement(workspace, &overview)?;
            let agent = overview
                .agents
                .iter()
                .find(|entry| entry.name == agent_name)?;

            let total_count =
                agent.triggers.len().saturating_add(agent.scheduled.len());
            let (room, preview_limit) = match placement {
                Placement::InspectorPreview => {
                    (PANEL_ROOM, DEFAULT_PREVIEW_LIMIT)
                }
                Placement::FullPage => {
                    (PAGE_ROOM, MAX_TRIGGERS + MAX_SCHEDULED)
                }
            };

            let mut remaining = preview_limit;
            let mut triggers = Vec::new();
            let mut seen_triggers = BTreeSet::new();
            for trigger in agent.triggers.iter().take(MAX_TRIGGERS) {
                if remaining == 0 {
                    break;
                }
                if trigger.name.trim().is_empty()
                    || !seen_triggers.insert(trigger.name.clone())
                {
                    continue;
                }
                remaining = remaining.saturating_sub(1);
                triggers.push(TriggerRow {
                    name: display(&trigger.name, 80),
                    kind_label: trigger_kind_label(&trigger.kind).to_owned(),
                    label: clipped(&trigger_label(&trigger.kind), room),
                    connection: trigger_connection(trigger).map(str::to_owned),
                    live: trigger.live,
                    next_ms: trigger.next.map(|sec| sec.saturating_mul(1000)),
                    last_ms: trigger.last.map(|sec| sec.saturating_mul(1000)),
                    error: trigger
                        .error
                        .as_deref()
                        .map(|err| display(err, 200)),
                });
            }

            let mut scheduled = Vec::new();
            let mut seen_scheduled = BTreeSet::new();
            for item in agent.scheduled.iter().take(MAX_SCHEDULED) {
                if remaining == 0 {
                    break;
                }
                if item.name.trim().is_empty()
                    || !seen_scheduled.insert(item.name.clone())
                {
                    continue;
                }
                remaining = remaining.saturating_sub(1);
                let repeats = !matches!(item.when, WhenData::Once { .. });
                let next_ms = item.next.saturating_mul(1000);
                let note = scheduled_note(item).map(|text| display(&text, 240));
                let pending =
                    read_pending_item(state, &agent.name, &item.name).is_some();
                let row_revision = digest((
                    &agent.name,
                    &item.name,
                    repeats,
                    next_ms,
                    &note,
                    pending,
                ));
                scheduled.push(ScheduledRow {
                    agent: agent.name.clone(),
                    name: item.name.clone(),
                    revision: row_revision,
                    repeats,
                    next_ms,
                    note,
                    pending,
                });
            }

            // Keep confirmation open ONLY if the exact (agent, name, revision)
            // scheduled row is still present and not pending.
            let confirming =
                read_confirm(state, &agent.name).and_then(|confirm| {
                    scheduled
                        .iter()
                        .find(|row| {
                            row.agent == confirm.agent
                                && row.name == confirm.name
                                && row.revision == confirm.revision
                                && !row.pending
                        })
                        .map(|row| row.name.clone())
                });

            let can_open_full = placement == Placement::InspectorPreview
                && !project_id.is_empty();
            let can_go_back =
                placement == Placement::FullPage && workspace.can_go_back();

            let revision = digest((
                placement,
                &agent.name,
                &project_id,
                total_count,
                preview_limit,
                &triggers,
                &scheduled,
                &confirming,
                can_open_full,
                can_go_back,
            ));

            Some(View {
                revision,
                placement,
                agent: agent.name.clone(),
                project_id,
                total_count,
                preview_limit,
                triggers,
                scheduled,
                confirming,
                can_open_full,
                can_go_back,
            })
        })?;

        Some(Self { view })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(&self, state: &mut RuneShellState, binding: &Binding) {
        let Some(live) = Self::capture(state) else {
            return;
        };
        if live.view.placement != self.view.placement
            || live.view.agent != self.view.agent
            || !live.admits(binding)
        {
            return;
        }

        match &binding.action {
            Action::OpenFull { project_id } => {
                if !live.view.can_open_full
                    || live.view.project_id != *project_id
                {
                    return;
                }
                clear_confirm(state, &live.view.agent);
                let mut params = BTreeMap::new();
                params.insert("project".to_owned(), project_id.clone());
                params
                    .insert(SECTION_PARAM.to_owned(), WAKES_SECTION.to_owned());
                state.navigate_workspace(Route::Plugin {
                    plugin: PLUGIN.to_owned(),
                    page: OVERVIEW_PAGE.to_owned(),
                    params,
                });
            }
            Action::Back {} => {
                if !live.view.can_go_back {
                    return;
                }
                clear_confirm(state, &live.view.agent);
                state.update_workspace(|ws| ((), ws.go_back()));
            }
            Action::RequestUnschedule { agent, name } => {
                let Some(row) = live.view.scheduled.iter().find(|entry| {
                    entry.agent == *agent
                        && entry.name == *name
                        && entry.revision == binding.revision
                        && !entry.pending
                }) else {
                    return;
                };
                write_confirm(
                    state,
                    &ConfirmState {
                        agent: row.agent.clone(),
                        name: row.name.clone(),
                        revision: row.revision.clone(),
                    },
                );
            }
            Action::CancelConfirm {} => {
                clear_confirm(state, &live.view.agent);
            }
            Action::ConfirmUnschedule { agent, name } => {
                let Some(row) = live.view.scheduled.iter().find(|entry| {
                    entry.agent == *agent
                        && entry.name == *name
                        && entry.revision == binding.revision
                        && !entry.pending
                }) else {
                    return;
                };
                let Some(confirm) = read_confirm(state, agent) else {
                    return;
                };
                if confirm.agent != row.agent
                    || confirm.name != row.name
                    || confirm.revision != row.revision
                {
                    clear_confirm(state, agent);
                    return;
                }
                clear_confirm(state, agent);

                let request = OperationId::new().to_string();
                let pending_req = PendingUnschedule {
                    agent: row.agent.clone(),
                    name: row.name.clone(),
                };
                if let Ok(value) = serde_json::to_value(&pending_req) {
                    state
                        .local_plugin_ui
                        .entry(WAKES_UI_NAMESPACE)
                        .or_default()
                        .insert(pending_req_key(&request), value);
                }
                write_pending_item(
                    state,
                    &row.agent,
                    &row.name,
                    &PendingItemState {
                        pending_request: request.clone(),
                    },
                );
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: PLUGIN.to_owned(),
                        action: json!({
                            "act": "unschedule",
                            "agent": row.agent,
                            "name": row.name,
                        }),
                        asker: None,
                        setup_scope: None,
                        request: Some(request),
                    },
                );
            }
        }
    }
}
