//! Bounded host projection, native free-text answer mounts, and identity-bound
//! action dispatch for agent questions and notes (issue #361).

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::{
    agents_notices::{
        Action,
        Binding,
        MAX_ANSWER_BYTES,
        MAX_CHOICES,
        MAX_NOTICES,
        NoticeKind,
        NoticeRow,
        Surface,
        View,
        answer_draft_key,
        answer_input_id,
        answer_slot_name,
    },
    binding::MountId,
    operation::OperationId,
};
use heiko_ui_kit_rune::theme::{Theme, Type, radius, size, sp, text_style};
use heiko_ui_plugin::{
    points::{self, AtApp},
    tree::draft_key,
};
use heiko_ui_state::{
    route::Route,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::{El, TextEdit, edit_access, text_input};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{canonical_digest as digest, display_capped as display};
use crate::state::RuneShellState;

const PLUGIN: &str = "heiko-agents";
const OVERVIEW_PAGE: &str = "agents";
const NOTICE_UI_NAMESPACE: &str = "heiko-agents-notices";
const PENDING_REQ_PREFIX: &str = "pending_req:";
const NOTICE_STATE_PREFIX: &str = "notice_state:";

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
    status: StatusData,
    #[serde(default)]
    chat: Option<String>,
    #[serde(default)]
    notices: Vec<NoticeData>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum StatusData {
    #[default]
    Waiting,
    Working,
    Paused,
    AtCap,
    Broken {
        #[serde(default)]
        error: String,
    },
}

#[derive(Debug, Deserialize)]
struct NoticeData {
    id: String,
    at: i64,
    text: String,
    #[serde(default)]
    choices: Option<Vec<String>>,
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
struct MountedAnswer {
    agent: String,
    notice_id: String,
}

/// Stable native mount table for free-text notice answer inputs so focus,
/// IME state, and in-progress drafts survive resize and notice reordering.
#[derive(Default)]
pub(super) struct AnswerMounts {
    by_slot: BTreeMap<String, MountId>,
    by_mount: BTreeMap<MountId, MountedAnswer>,
}

impl AnswerMounts {
    pub(super) fn slot_mount(
        &mut self,
        slot: &str,
        agent: &str,
        notice_id: &str,
    ) -> MountId {
        if let Some(&existing) = self.by_slot.get(slot) {
            return existing;
        }
        let id = MountId::allocate().expect("agent notice answer mount");
        self.by_slot.insert(slot.to_owned(), id);
        self.by_mount.insert(
            id,
            MountedAnswer {
                agent: agent.to_owned(),
                notice_id: notice_id.to_owned(),
            },
        );
        id
    }

    pub(super) fn draw_mount(
        &self,
        mount: MountId,
        notices: &AgentsNotices,
        state: &RuneShellState,
        theme: &Theme,
    ) -> Option<El> {
        let mounted = self.by_mount.get(&mount)?;
        let row = notices.view.notices.iter().find(|entry| {
            entry.agent == mounted.agent
                && entry.notice_id == mounted.notice_id
                && entry.kind == NoticeKind::FreeText
        })?;
        Some(draw_answer_field(state, row, theme))
    }
}

fn pending_req_key(request: &str) -> String {
    format!("{PENDING_REQ_PREFIX}{request}")
}

fn notice_state_key(agent: &str, notice_id: &str) -> String {
    format!("{NOTICE_STATE_PREFIX}{agent}\u{1f}{notice_id}")
}

fn read_notice_local_state(
    state: &RuneShellState,
    agent: &str,
    notice_id: &str,
) -> NoticeLocalState {
    state
        .local_plugin_ui
        .get(NOTICE_UI_NAMESPACE)
        .and_then(|map| map.get(&notice_state_key(agent, notice_id)))
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default()
}

fn write_notice_local_state(
    state: &mut RuneShellState,
    agent: &str,
    notice_id: &str,
    local: &NoticeLocalState,
) {
    if let Ok(value) = serde_json::to_value(local) {
        state
            .local_plugin_ui
            .entry(NOTICE_UI_NAMESPACE)
            .or_default()
            .insert(notice_state_key(agent, notice_id), value);
    }
}

fn remove_notice_local_state(
    state: &mut RuneShellState,
    agent: &str,
    notice_id: &str,
) {
    if let Some(map) = state.local_plugin_ui.get_mut(NOTICE_UI_NAMESPACE) {
        map.remove(&notice_state_key(agent, notice_id));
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

fn active_surface_and_filter(
    workspace: &HeadlessWorkspace,
    overview: &OverviewData,
) -> Option<(Surface, Option<String>)> {
    match workspace.route() {
        Route::Plugin {
            plugin,
            page,
            params,
        } if plugin == PLUGIN
            && page == OVERVIEW_PAGE
            && !params.contains_key("section") =>
        {
            Some((Surface::Overview, None))
        }
        Route::Inbox { done: false, .. } => {
            let filter = workspace.active_project_id().and_then(|project| {
                agent_of_project(workspace, project.as_str())
            });
            Some((Surface::Inbox, filter))
        }
        Route::Run(run_id) => {
            let run_str = run_id.0.as_ref();
            let by_chat = overview
                .agents
                .iter()
                .find(|agent| agent.chat.as_deref() == Some(run_str))
                .map(|agent| agent.name.clone());
            if let Some(agent_name) = by_chat {
                return Some((Surface::Inspector, Some(agent_name)));
            }
            let project_agent = workspace
                .synced
                .runs
                .iter()
                .find(|run| run.id == *run_id)
                .and_then(|run| {
                    agent_of_project(workspace, run.project.as_str())
                });
            project_agent.map(|name| (Surface::Inspector, Some(name)))
        }
        _ => None,
    }
}

fn read_draft(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
    agent: &str,
    notice_id: &str,
) -> String {
    let input_key = answer_input_id(agent, notice_id);
    if let Some(edit) = state.plugin_inputs.get(&input_key) {
        return edit.text.clone();
    }
    let dkey = draft_key(&input_key);
    if let Some(local) = state.local_plugin_ui.get(PLUGIN)
        && let Some(val) = local.get(&dkey)
    {
        return val.as_str().unwrap_or_default().to_owned();
    }
    workspace
        .synced
        .ui_state
        .of(PLUGIN)
        .get(&dkey)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn write_draft(
    state: &mut RuneShellState,
    agent: &str,
    notice_id: &str,
    text: String,
) {
    let input_key = answer_input_id(agent, notice_id);
    let dkey = draft_key(&input_key);
    state
        .plugin_inputs
        .insert(input_key, TextEdit::new(text.clone()));
    state
        .local_plugin_ui
        .entry(PLUGIN)
        .or_default()
        .insert(dkey, Value::String(text));
}

fn clear_draft(state: &mut RuneShellState, agent: &str, notice_id: &str) {
    let input_key = answer_input_id(agent, notice_id);
    let dkey = draft_key(&input_key);
    state.plugin_inputs.remove(&input_key);
    state
        .local_plugin_ui
        .entry(PLUGIN)
        .or_default()
        .insert(dkey, Value::Null);
}

fn provider_waiting_count(
    state: &RuneShellState,
    overview: &OverviewData,
    agent_filter: Option<&str>,
) -> usize {
    let from_waiting_point: Option<usize> =
        crate::plugins::contributions_by(state, points::WAITING, &AtApp)
            .into_iter()
            .find(|(owner, _)| *owner == PLUGIN)
            .map(|(_, waiting)| {
                waiting
                    .groups
                    .iter()
                    .filter(|group| {
                        agent_filter.is_none_or(|filter| group.name == filter)
                    })
                    .map(|group| group.items.len())
                    .sum()
            });
    if let Some(count) = from_waiting_point {
        return count;
    }
    overview
        .agents
        .iter()
        .filter(|agent| agent_filter.is_none_or(|filter| agent.name == filter))
        .map(|agent| {
            agent.notices.len()
                + usize::from(matches!(agent.status, StatusData::AtCap))
        })
        .sum()
}

fn draw_answer_field(
    state: &RuneShellState,
    row: &NoticeRow,
    theme: &Theme,
) -> El {
    let input_key = row.input_key.clone();
    let dkey = answer_draft_key(&row.agent, &row.notice_id);
    let edit = state
        .plugin_inputs
        .get(&input_key)
        .cloned()
        .unwrap_or_else(|| TextEdit::new(row.draft.clone()));
    let agent_edit = row.agent.clone();
    let notice_edit = row.notice_id.clone();
    let key_edit = input_key.clone();
    let initial_draft = row.draft.clone();
    let key_change = input_key.clone();
    let dkey_change = dkey;

    text_input(&edit, text_style(Type::BODY))
        .key(input_key)
        .label(format!("{} answer for {}", row.agent, row.notice_id))
        .color(theme.text)
        .placeholder("Your answer", theme.dim)
        .single_line()
        .w_full()
        .min_w(0.0)
        .padding(sp(2.0))
        .radius(radius::CARD)
        .border(size::LINE, theme.border)
        .on_edit(edit_access(move |s: &mut RuneShellState| {
            let live_ok = s.with_workspace(|ws| {
                read_overview(ws).is_some_and(|overview| {
                    overview.agents.iter().any(|agent| {
                        agent.name == agent_edit
                            && agent.notices.iter().any(|notice| {
                                notice.id == notice_edit
                                    && matches!(
                                        notice.choices.as_deref(),
                                        Some([])
                                    )
                            })
                    })
                })
            });
            let pending = read_notice_local_state(s, &agent_edit, &notice_edit)
                .pending_request
                .is_some();
            if !live_ok || pending {
                return s.client_editors.ignore();
            }
            s.plugin_inputs
                .entry(key_edit.clone())
                .or_insert_with(|| TextEdit::new(initial_draft.clone()))
        }))
        .on_input_change(move |s: &mut RuneShellState, _tx| {
            if let Some(current) = s.plugin_inputs.get(&key_change) {
                let text = current.text.clone();
                s.local_plugin_ui
                    .entry(PLUGIN)
                    .or_default()
                    .insert(dkey_change.clone(), Value::String(text));
            }
        })
}

/// Records the host's completion or rejection for a tracked notice action.
///
/// Correlates strictly by `request` ID so duplicate or stale completions are
/// ignored without touching other notices or clobbering drafts. On rejection,
/// the user's draft is retained intact so they can edit and retry.
pub(crate) fn finish_action(
    state: &mut RuneShellState,
    plugin: &str,
    request: &str,
    error: Option<&str>,
) {
    if plugin != PLUGIN || request.is_empty() {
        return;
    }
    let key = pending_req_key(request);
    let pending: Option<PendingNotice> = state
        .local_plugin_ui
        .get_mut(NOTICE_UI_NAMESPACE)
        .and_then(|map| map.remove(&key))
        .and_then(|value| serde_json::from_value(value).ok());
    let Some(pending) = pending else {
        return;
    };

    let current =
        read_notice_local_state(state, &pending.agent, &pending.notice_id);
    if current.pending_request.as_deref() != Some(request) {
        return;
    }

    match error {
        Some(message) => {
            write_notice_local_state(
                state,
                &pending.agent,
                &pending.notice_id,
                &NoticeLocalState {
                    pending_request: None,
                    error: Some(display(message, 240)),
                },
            );
        }
        None => {
            remove_notice_local_state(
                state,
                &pending.agent,
                &pending.notice_id,
            );
            if let Some(submitted) = pending.submitted_draft {
                let live_draft = state.with_workspace(|ws| {
                    read_draft(state, ws, &pending.agent, &pending.notice_id)
                });
                if live_draft == submitted {
                    clear_draft(state, &pending.agent, &pending.notice_id);
                }
            }
        }
    }
}

#[derive(PartialEq)]
pub(super) struct AgentsNotices {
    pub(super) view: View,
}

impl AgentsNotices {
    pub(super) fn capture(state: &RuneShellState) -> Option<Self> {
        let (surface, agent_filter, overview, notices) =
            state.with_workspace(|workspace| {
                let overview = read_overview(workspace)?;
                let (surface, agent_filter) =
                    active_surface_and_filter(workspace, &overview)?;
                let mut seen = BTreeSet::new();
                let mut rows = Vec::new();
                for agent in &overview.agents {
                    if agent.name.trim().is_empty() {
                        continue;
                    }
                    if let Some(filter) = agent_filter.as_deref()
                        && agent.name != filter
                    {
                        continue;
                    }
                    for notice in &agent.notices {
                        if rows.len() >= MAX_NOTICES {
                            break;
                        }
                        if notice.id.trim().is_empty() {
                            continue;
                        }
                        if !seen.insert((agent.name.clone(), notice.id.clone()))
                        {
                            continue;
                        }
                        let (kind, choices) = match &notice.choices {
                            None => (NoticeKind::Note, Vec::new()),
                            Some(choices) if !choices.is_empty() => (
                                NoticeKind::Choices,
                                choices
                                    .iter()
                                    .take(MAX_CHOICES)
                                    .cloned()
                                    .collect(),
                            ),
                            Some(_) => (NoticeKind::FreeText, Vec::new()),
                        };
                        let local = read_notice_local_state(
                            state,
                            &agent.name,
                            &notice.id,
                        );
                        let pending = local.pending_request.is_some();
                        let draft = if kind == NoticeKind::FreeText {
                            read_draft(
                                state,
                                workspace,
                                &agent.name,
                                &notice.id,
                            )
                        } else {
                            String::new()
                        };
                        let input_key =
                            answer_input_id(&agent.name, &notice.id);
                        let text = display(&notice.text, 512);
                        let at_ms = notice.at.saturating_mul(1000);
                        let revision = digest((
                            surface,
                            &agent.name,
                            &notice.id,
                            kind,
                            &text,
                            at_ms,
                            &choices,
                            pending,
                        ));
                        rows.push(NoticeRow {
                            agent: agent.name.clone(),
                            notice_id: notice.id.clone(),
                            revision,
                            kind,
                            text,
                            at_ms,
                            choices,
                            draft,
                            pending,
                            error: local.error,
                            input_key,
                        });
                    }
                }
                Some((surface, agent_filter, overview, rows))
            })?;

        let waiting_count =
            provider_waiting_count(state, &overview, agent_filter.as_deref());
        let revision = digest((
            surface,
            waiting_count,
            notices
                .iter()
                .map(|row| {
                    (
                        &row.agent,
                        &row.notice_id,
                        &row.revision,
                        &row.draft,
                        &row.error,
                    )
                })
                .collect::<Vec<_>>(),
        ));

        Some(Self {
            view: View {
                revision,
                surface,
                waiting_count,
                notices,
            },
        })
    }

    pub(super) fn mounts(
        &self,
        answer_mounts: &mut AnswerMounts,
    ) -> BTreeMap<String, MountId> {
        let mut mounts = BTreeMap::new();
        for row in &self.view.notices {
            if row.kind != NoticeKind::FreeText {
                continue;
            }
            let slot = answer_slot_name(&row.agent, &row.notice_id);
            let mount_id =
                answer_mounts.slot_mount(&slot, &row.agent, &row.notice_id);
            mounts.insert(slot, mount_id);
        }
        mounts
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(&self, state: &mut RuneShellState, binding: &Binding) {
        let Some(live) = Self::capture(state) else {
            return;
        };
        if live.view.surface != self.view.surface || !live.admits(binding) {
            return;
        }

        match &binding.action {
            Action::SetDraft {
                agent,
                notice_id,
                text,
            } => {
                if text.len() > MAX_ANSWER_BYTES {
                    return;
                }
                write_draft(state, agent, notice_id, text.clone());
            }
            Action::Answer {
                agent,
                notice_id,
                answer,
            } => {
                let Some(row) = live.view.notices.iter().find(|entry| {
                    entry.agent == *agent && entry.notice_id == *notice_id
                }) else {
                    return;
                };
                if row.pending {
                    return;
                }
                let (normalized, submitted_draft) = match row.kind {
                    NoticeKind::Note => return,
                    NoticeKind::Choices => {
                        if !row.choices.iter().any(|choice| choice == answer) {
                            return;
                        }
                        (answer.clone(), None)
                    }
                    NoticeKind::FreeText => {
                        let trimmed = answer.trim();
                        if trimmed.is_empty() || answer.len() > MAX_ANSWER_BYTES
                        {
                            return;
                        }
                        (trimmed.to_owned(), Some(row.draft.clone()))
                    }
                };
                let request = OperationId::new().to_string();
                let pending = PendingNotice {
                    agent: agent.clone(),
                    notice_id: notice_id.clone(),
                    submitted_draft,
                };
                if let Ok(value) = serde_json::to_value(&pending) {
                    state
                        .local_plugin_ui
                        .entry(NOTICE_UI_NAMESPACE)
                        .or_default()
                        .insert(pending_req_key(&request), value);
                }
                write_notice_local_state(
                    state,
                    agent,
                    notice_id,
                    &NoticeLocalState {
                        pending_request: Some(request.clone()),
                        error: None,
                    },
                );
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: PLUGIN.to_owned(),
                        action: json!({
                            "act": "answer",
                            "agent": agent,
                            "notice": notice_id,
                            "answer": normalized,
                        }),
                        asker: None,
                        setup_scope: None,
                        request: Some(request),
                    },
                );
            }
            Action::Dismiss { agent, notice_id } => {
                let Some(row) = live.view.notices.iter().find(|entry| {
                    entry.agent == *agent && entry.notice_id == *notice_id
                }) else {
                    return;
                };
                if row.pending || row.kind != NoticeKind::Note {
                    return;
                }
                let request = OperationId::new().to_string();
                let pending = PendingNotice {
                    agent: agent.clone(),
                    notice_id: notice_id.clone(),
                    submitted_draft: None,
                };
                if let Ok(value) = serde_json::to_value(&pending) {
                    state
                        .local_plugin_ui
                        .entry(NOTICE_UI_NAMESPACE)
                        .or_default()
                        .insert(pending_req_key(&request), value);
                }
                write_notice_local_state(
                    state,
                    agent,
                    notice_id,
                    &NoticeLocalState {
                        pending_request: Some(request.clone()),
                        error: None,
                    },
                );
                // Preserves `heiko-agents`'s `requires_phone_page_binding` contract:
                // `Dismiss` is only dispatched when bound to the live `(agent, notice_id)`
                // Note on the active surface and correlated by exact `request` ID.
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: PLUGIN.to_owned(),
                        action: json!({
                            "act": "dismiss",
                            "agent": agent,
                            "notice": notice_id,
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
