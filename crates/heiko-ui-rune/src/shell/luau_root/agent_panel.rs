//! Bounded host projection and revision-bound action dispatch for the agent
//! run banner, event cards, and inspector summary (issue #362).

use heiko_agent::tool::RunId;
use heiko_ui_client::agent_panel::{
    ALLOWANCE_BARS,
    Action,
    Binding,
    EventCard,
    EventRow,
    MAX_DATA_PREVIEW_BYTES,
    MAX_DIAGNOSTIC_BYTES,
    MAX_EVENT_CARDS,
    MAX_EVENTS_PER_CARD,
    MAX_VERSIONS,
    StatusKind,
    VersionRow,
    VersionState,
    View,
};
use heiko_ui_state::{
    route::Route,
    view::Item,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{canonical_digest as digest, display_capped as display};
use crate::{ShellAction, state::RuneShellState};

const PLUGIN: &str = "heiko-agents";

const EVENT_KINDS: [&str; 9] = [
    "schedule",
    "command",
    "poll",
    "stream",
    "mcp",
    "message",
    "version",
    "answer",
    "scheduled",
];

/// Lightweight deserialization of `heiko-agents`'s catalog `plugin_data`.
/// Intentionally omits `secrets`, actor objects, and any internal diagnostic
/// fields so private data can never enter the client snapshot.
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
    versions: Vec<VersionData>,
    #[serde(default)]
    used_today: u64,
    #[serde(default)]
    cap_today: u64,
    #[serde(default)]
    queued: usize,
    #[serde(default)]
    model: String,
    #[serde(default)]
    effort: String,
    #[serde(default)]
    chat: Option<String>,
    #[serde(default)]
    sandbox: Option<String>,
    #[serde(default)]
    notices: Vec<NoticeStub>,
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
struct TestResultData {
    #[serde(default)]
    passed: bool,
}

#[derive(Debug, Deserialize)]
struct VersionData {
    #[serde(default)]
    commit: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    tests: Vec<TestResultData>,
    #[serde(default)]
    live: bool,
    #[serde(default)]
    error: Option<String>,
}

/// Minimal stub for counting pending notices without copying private payload.
#[derive(Debug, Deserialize)]
struct NoticeStub {
    #[serde(default)]
    id: String,
}

fn read_overview(workspace: &HeadlessWorkspace) -> Option<OverviewData> {
    let raw = workspace.synced.catalog.plugin_data.get(PLUGIN)?;
    serde_json::from_value(raw.json().clone()).ok()
}

fn project_agent_name(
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
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

fn status_kind(status: &StatusData) -> StatusKind {
    match status {
        StatusData::Working => StatusKind::Working,
        StatusData::Waiting => StatusKind::Waiting,
        StatusData::Paused => StatusKind::Paused,
        StatusData::AtCap => StatusKind::AtCap,
        StatusData::Broken { .. } => StatusKind::Broken,
    }
}

fn status_label(status: &StatusData) -> &'static str {
    match status {
        StatusData::Working => "working",
        StatusData::Waiting => "waiting",
        StatusData::Paused => "paused",
        StatusData::AtCap => "at its cap",
        StatusData::Broken { .. } => "broken",
    }
}

fn used_share(used_today: u64, cap_today: u64) -> f32 {
    if cap_today == 0 {
        return 1.0;
    }
    (used_today as f64 / cap_today as f64).min(1.0) as f32
}

fn waits_on_you(agent: &AgentData) -> usize {
    let state_wait =
        matches!(agent.status, StatusData::AtCap | StatusData::Broken { .. });
    let notice_count = agent
        .notices
        .iter()
        .filter(|notice| !notice.id.trim().is_empty())
        .count();
    notice_count + usize::from(state_wait)
}

/// Sanitizes and bounds diagnostic text (`sandbox` warning or `Broken` error):
/// keeps only the first non-empty line so multi-line internal stack traces or
/// private diagnostic trailers are never projected into client state, and caps
/// the result at `MAX_DIAGNOSTIC_BYTES`.
fn sanitize_diagnostic(raw: &str) -> Option<String> {
    let first_line =
        raw.lines().map(str::trim).find(|line| !line.is_empty())?;
    let cleaned: String =
        first_line.chars().filter(|ch| !ch.is_control()).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(display(trimmed, MAX_DIAGNOSTIC_BYTES))
}

/// Parses a `[events · N · span]` user message in the same format produced by
/// `heiko-agents`'s `event::Batch::message` / `event::Message::parse`.
pub(super) fn parse_event_card(text: &str) -> Option<EventCard> {
    let mut lines = text.lines();
    let header = lines
        .next()?
        .strip_prefix("[events · ")?
        .strip_suffix(']')?;
    let (count_str, span) = header.split_once(" · ")?;
    let count: usize = count_str.parse().ok()?;
    let mut parsed = 0usize;
    let mut events = Vec::with_capacity(count.min(MAX_EVENTS_PER_CARD));
    while let Some(line) = lines.next() {
        let fields: Vec<&str> = line.strip_prefix("- ")?.split(" · ").collect();
        let [trigger, kind, id, time] = fields[..] else {
            return None;
        };
        if !EVENT_KINDS.contains(&kind) {
            return None;
        }
        let data = lines.next()?.strip_prefix("  ")?;
        parsed += 1;
        if events.len() < MAX_EVENTS_PER_CARD {
            let data_preview = if data.is_empty() || data == "null" {
                String::new()
            } else {
                let single_line: String =
                    data.chars().filter(|ch| !ch.is_control()).collect();
                display(single_line.trim(), MAX_DATA_PREVIEW_BYTES)
            };
            events.push(EventRow {
                kind: kind.to_owned(),
                trigger: display(trigger, 80),
                id: display(id, 120),
                data_preview,
                time: display(time, 32),
            });
        }
    }
    (parsed == count).then(|| EventCard {
        count,
        span: display(span, 64),
        events,
    })
}

fn project_versions(versions: &[VersionData]) -> Vec<VersionRow> {
    versions
        .iter()
        .take(MAX_VERSIONS)
        .map(|version| {
            let state = if version.live {
                VersionState::Live
            } else if version.error.is_some() {
                VersionState::Failed
            } else {
                VersionState::Earlier
            };
            let passed_tests =
                version.tests.iter().filter(|test| test.passed).count();
            let total_tests = version.tests.len();
            let commit_short: String = version.commit.chars().take(8).collect();
            VersionRow {
                commit_short,
                summary: display(&version.summary, 160),
                state,
                passed_tests,
                total_tests,
            }
        })
        .collect()
}

fn project_latest_events(items: &[Item]) -> Vec<EventCard> {
    let mut cards: Vec<EventCard> = items
        .iter()
        .filter_map(|item| match item {
            Item::User(body) => parse_event_card(body),
            _ => None,
        })
        .collect();
    if cards.len() > MAX_EVENT_CARDS {
        let drop_count = cards.len() - MAX_EVENT_CARDS;
        cards.drain(..drop_count);
    }
    cards
}

#[derive(PartialEq)]
pub(super) struct AgentPanel {
    pub(super) run_id: RunId,
    pub(super) view: View,
}

impl AgentPanel {
    /// Captures the bounded agent panel snapshot for the active run.
    /// Returns `None` for ordinary non-agent runs, closed runs, side chats in
    /// an agent project, or when the agent has been revoked from the catalog.
    pub(super) fn capture(state: &RuneShellState) -> Option<Self> {
        state.with_workspace(|workspace| Self::capture_workspace(workspace))
    }

    pub(super) fn capture_workspace(
        workspace: &HeadlessWorkspace,
    ) -> Option<Self> {
        let Route::Run(run_id) = workspace.route() else {
            return None;
        };
        if workspace.synced.closed.contains(run_id) {
            return None;
        }
        let live_run =
            workspace.synced.runs.iter().find(|run| run.id == *run_id)?;
        let agent_name =
            project_agent_name(workspace, live_run.project.as_str())?;
        let overview = read_overview(workspace)?;
        let run_str = run_id.0.as_ref();
        let agent = overview.agents.iter().find(|entry| {
            entry.name == agent_name && entry.chat.as_deref() == Some(run_str)
        })?;

        let status = status_kind(&agent.status);
        let paused = status == StatusKind::Paused;
        let at_cap = status == StatusKind::AtCap;
        let share = used_share(agent.used_today, agent.cap_today);
        let lit = (share * ALLOWANCE_BARS as f32).round() as u32;
        let allowance_lit = if share > 0.0 { lit.max(1) } else { 0 };
        let allowance_percent = format!("{:.0}%", share * 100.0);
        let waits = waits_on_you(agent);
        let versions = project_versions(&agent.versions);
        let latest_events = project_latest_events(&live_run.items);
        let sandbox_warning =
            agent.sandbox.as_deref().and_then(sanitize_diagnostic);
        let broken_error = match &agent.status {
            StatusData::Broken { error } => sanitize_diagnostic(error),
            _ => None,
        };
        let model = display(&agent.model, 80);
        let effort = display(&agent.effort, 32);
        let can_pause = !paused;
        let can_resume = paused;
        let can_allow_more = at_cap;
        let can_open_details = true;
        let has_wakes_slot = true;
        let has_keys_slot = true;

        let revision = digest((
            run_str,
            &agent.name,
            status,
            &model,
            &effort,
            agent.queued,
            waits,
            agent.used_today,
            agent.cap_today,
            &versions,
            &latest_events,
            &sandbox_warning,
            &broken_error,
        ));

        Some(Self {
            run_id: run_id.clone(),
            view: View {
                revision,
                run_id: run_str.to_owned(),
                agent: agent.name.clone(),
                status,
                status_label: status_label(&agent.status).to_owned(),
                model,
                effort,
                queued: agent.queued,
                waits,
                allowance_percent,
                allowance_lit,
                allowance_total: ALLOWANCE_BARS,
                can_pause,
                can_resume,
                can_allow_more,
                can_open_details,
                versions,
                latest_events,
                sandbox_warning,
                broken_error,
                has_wakes_slot,
                has_keys_slot,
            },
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(&self, state: &mut RuneShellState, binding: &Binding) {
        let Some(live) = Self::capture(state) else {
            return;
        };
        if live.run_id != self.run_id
            || live.view.agent != self.view.agent
            || !live.admits(binding)
        {
            return;
        }

        match &binding.action {
            Action::Pause { agent } => {
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: PLUGIN.to_owned(),
                        action: json!({
                            "act": "pause",
                            "agent": agent,
                        }),
                        asker: None,
                        setup_scope: None,
                        request: None,
                    },
                );
            }
            Action::Resume { agent } => {
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: PLUGIN.to_owned(),
                        action: json!({
                            "act": "resume",
                            "agent": agent,
                        }),
                        asker: None,
                        setup_scope: None,
                        request: None,
                    },
                );
            }
            Action::AllowMore { agent } => {
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: PLUGIN.to_owned(),
                        action: json!({
                            "act": "allow_more",
                            "agent": agent,
                        }),
                        asker: None,
                        setup_scope: None,
                        request: None,
                    },
                );
            }
            Action::OpenDetails {} => {
                let already_open = if state.layout.allows_inspector() {
                    state.inspector_open
                } else {
                    state.overlay.is_inspector()
                };
                if !already_open {
                    state.apply(ShellAction::ToggleInspector);
                }
            }
        }
    }
}
