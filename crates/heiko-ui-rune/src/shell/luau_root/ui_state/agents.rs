//! Direct-bridge `window.state` projection for the remaining shell-side
//! `heiko-agents` screens (`agents_overview`, `agents_notices`, `agent_panel`,
//! `agent_wakes` and `agent_keys`).

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::bridge::state::agents::{
    AgentNoticeRow,
    AgentOverviewRow,
    AgentPanelState,
    AgentPlacement,
    AgentScheduledRow,
    AgentSection,
    AgentTriggerRow,
    AgentVersionRow,
    AgentWakeChip,
    AgentWakesState,
    AgentsOverviewState,
    AllowanceMeter,
    NoticeBody,
    NoticeDelivery,
    NoticeTarget,
};
use heiko_ui_plugin::{
    OwnerId,
    agents::{
        Agent,
        NAME as AGENTS_PLUGIN,
        NoticeKind,
        Scheduled,
        Status as AgentStatus,
        TimerAction,
        Version,
        VersionState,
        When,
        work::CheckoutListing,
    },
};
use heiko_ui_state::{route::Route, workspace::headless::HeadlessWorkspace};
use serde_json::{Map, Value};

use super::insert_opt;
use crate::{
    RuneShellState,
    shell::luau_root::{
        clipped,
        display_capped as display,
        plugin_helpers as ph,
    },
    state::submission::Save,
};

// ---------------------------------------------------------------------------
// Shared constants & helpers
// ---------------------------------------------------------------------------

pub(crate) const AGENTS_OVERVIEW_PAGE: &str = "agents";
pub(crate) const SECTION_PARAM: &str = "section";

const ALLOWANCE_BARS: u32 = 12;

/// Inserts direct-bridge state keys for Agents into `window.state`.
pub(super) fn insert(
    state: &RuneShellState,
    map: &mut Map<String, Value>,
) -> Vec<NoticeTarget> {
    let (overview, panel, wakes, keys, notices_capture) =
        state.with_workspace(|ws| {
            (
                capture_agents_overview(ws),
                capture_agent_panel(ws),
                capture_agent_wakes(state, ws),
                super::super::agent_keys::capture(state, ws),
                capture_agents_notices_workspace(state, ws),
            )
        });

    insert_opt(map, "agents_overview", overview);
    insert_opt(map, "agent_panel", panel);
    insert_opt(map, "agent_wakes", wakes);
    insert_opt(map, "agent_keys", keys);
    let mut fields = Vec::new();
    if let Some(notices) = notices_capture {
        fields.extend(notices.iter().filter_map(|row| {
            matches!(row.body, NoticeBody::FreeText { .. })
                .then_some(row.target)
        }));
        super::insert_view(map, "agents_notices", &notices);
    }
    fields
}

pub(crate) fn plugin_route_params<'a>(
    ws: &'a HeadlessWorkspace,
    expected_plugin: &str,
    expected_page: &str,
) -> Option<&'a BTreeMap<String, String>> {
    match ws.route() {
        Route::Plugin {
            plugin,
            page,
            params,
        } if plugin == expected_plugin && page == expected_page => Some(params),
        _ => None,
    }
}

fn secs_to_ms(secs: i64) -> i64 {
    secs.saturating_mul(1000)
}

fn status_str(status: &AgentStatus) -> &'static str {
    match status {
        AgentStatus::Working => "working",
        AgentStatus::Waiting => "waiting",
        AgentStatus::Paused => "paused",
        AgentStatus::AtCap => "at_cap",
        AgentStatus::Broken { .. } => "broken",
    }
}

fn allowance_meter(agent: &Agent) -> AllowanceMeter {
    let share = agent.used_share();
    let lit = (share * ALLOWANCE_BARS as f32).round() as u32;
    AllowanceMeter {
        percent: format!("{:.0}%", share * 100.0),
        lit: if share > 0.0 { lit.max(1) } else { 0 },
        total: ALLOWANCE_BARS,
        extend: agent.extension(),
    }
}

fn events_label(count: usize) -> String {
    if count == 0 {
        "no events".to_owned()
    } else {
        heiko_ui_data::format::counted(count, "event")
    }
}

pub(crate) fn live_chat_run(
    ws: &HeadlessWorkspace,
    owner_id: heiko_ui_plugin::OwnerId,
    chat: Option<&str>,
) -> Option<String> {
    let chat = chat.map(str::trim).filter(|id| !id.is_empty())?;
    let run_id = RunId(chat.into());
    if ws.synced.is_closed(&run_id)
        || ws
            .synced
            .runs
            .iter()
            .find(|r| r.id == run_id)
            .is_none_or(|r| r.owner != owner_id)
    {
        return None;
    }
    Some(chat.to_owned())
}

// ---------------------------------------------------------------------------
// 1. agents_overview
// ---------------------------------------------------------------------------

pub(crate) fn is_overview_route(ws: &HeadlessWorkspace) -> bool {
    plugin_route_params(ws, AGENTS_PLUGIN, AGENTS_OVERVIEW_PAGE)
        .is_some_and(|p| !p.contains_key(SECTION_PARAM))
}

fn capture_agents_overview(
    ws: &HeadlessWorkspace,
) -> Option<AgentsOverviewState> {
    if !is_overview_route(ws) {
        return None;
    }
    let agents = ph::read_overview(ws).map_or(&[][..], |x| x.agents.as_slice());
    let mut rows = Vec::with_capacity(agents.len());
    let mut waits = 0usize;

    for agent in agents {
        let has_chat =
            live_chat_run(ws, agent.id.scope(), agent.chat.as_deref())
                .is_some();
        waits = waits.saturating_add(agent.waits_on_you());

        let next_wake = agent.next();
        let caption = match (&agent.status, next_wake) {
            (AgentStatus::Working, _) => Some(events_label(agent.queued)),
            (AgentStatus::Paused | AgentStatus::AtCap, _) => {
                Some(format!("{} waiting", events_label(agent.queued)))
            }
            (AgentStatus::Waiting, Some(_)) => Some("scheduled".to_owned()),
            _ => None,
        };
        let wakes = agent
            .triggers
            .iter()
            .take(8)
            .map(|t| AgentWakeChip {
                kind: t.kind_label(),
                label: display(&t.label(&agent.name), 120),
                error: t.error().is_some(),
            })
            .collect();
        let last_line = agent.last.as_ref().map(|l| display(&l.line, 160));

        rows.push(AgentOverviewRow {
            id: agent.id,
            name: display(&agent.name, 80),
            purpose: display(&agent.purpose, 240),
            status: status_str(&agent.status),
            caption,
            sandbox_warning: agent.sandbox.as_deref().map(|w| display(w, 200)),
            wakes,
            last_line,
            allowance: allowance_meter(agent),
            has_chat,
        });
    }

    Some(AgentsOverviewState { waits, rows })
}

// ---------------------------------------------------------------------------
// 2. agents_notices
// ---------------------------------------------------------------------------

/// The personal Inbox gathers the whole team. A named Inbox sees its own cards.
pub(super) fn notice_agents(
    ws: &HeadlessWorkspace,
    scope: OwnerId,
) -> impl Iterator<Item = &Agent> {
    ph::read_overview(ws)
        .into_iter()
        .flat_map(|overview| &overview.agents)
        .filter(move |agent| {
            !agent.notices.is_empty()
                && scope.agent().is_none_or(|id| id == agent.id)
        })
}

impl RuneShellState {
    pub(crate) fn inbox_notice_count(&self) -> usize {
        self.with_workspace(|ws| {
            notice_agents(ws, ws.owner)
                .map(|agent| agent.notices.len())
                .sum()
        })
    }
}

fn notice_scope(ws: &HeadlessWorkspace) -> Option<OwnerId> {
    if let Some(params) =
        plugin_route_params(ws, AGENTS_PLUGIN, AGENTS_OVERVIEW_PAGE)
        && !params.contains_key(SECTION_PARAM)
    {
        return match params.get("agent") {
            Some(id) => id.parse().ok().map(OwnerId::Agent),
            None => Some(OwnerId::Personal),
        };
    }
    match ws.route() {
        Route::Inbox { done: false, .. } => Some(ws.owner),
        Route::Run(id) => ws.owned_run(id)?.owner.agent().map(OwnerId::Agent),
        _ => None,
    }
}

pub(crate) fn notice_kind(
    ws: &HeadlessWorkspace,
    target: NoticeTarget,
) -> Option<&NoticeKind> {
    ph::read_overview(ws)?
        .owner(target.agent.scope())?
        .notices
        .iter()
        .find(|n| n.id == target.notice_id)
        .map(|n| &n.kind)
}

pub(crate) fn live_notice(
    state: &RuneShellState,
    target: NoticeTarget,
) -> Option<NoticeKind> {
    if state.notice_saves.is_pending(&target) {
        return None;
    }
    state.with_workspace(|ws| {
        if notice_scope(ws)?
            .agent()
            .is_some_and(|id| id != target.agent)
        {
            return None;
        }
        notice_kind(ws, target).cloned()
    })
}

fn capture_agents_notices_workspace(
    state: &RuneShellState,
    ws: &HeadlessWorkspace,
) -> Option<Vec<AgentNoticeRow>> {
    let mut notices = Vec::new();
    for agent in notice_agents(ws, notice_scope(ws)?) {
        for notice in &agent.notices {
            let target = NoticeTarget {
                agent: agent.id,
                notice_id: notice.id,
            };
            let delivery = match state.notice_saves.get(&target) {
                Some(save) if save.pending() => NoticeDelivery::Pending,
                Some(save) if let Some(error) = save.error() => {
                    NoticeDelivery::Failed {
                        error: display(error, 240),
                    }
                }
                _ => NoticeDelivery::Ready,
            };
            let text = || notice.text.as_str().to_owned();
            let body = match &notice.kind {
                NoticeKind::Note | NoticeKind::Reminder { .. } => {
                    NoticeBody::Note { text: text() }
                }
                NoticeKind::Repository { request } => NoticeBody::Repository {
                    repo: request.repo.as_str().to_owned(),
                    clone_required: matches!(
                        request.listing,
                        CheckoutListing::Unlisted
                    ),
                },
                NoticeKind::Choices { choices } => NoticeBody::Choices {
                    text: text(),
                    choices: choices.as_slice().to_vec(),
                },
                NoticeKind::FreeText => NoticeBody::FreeText {
                    text: text(),
                    can_submit: state
                        .plugin_inputs
                        .get(&target.input_key())
                        .is_some_and(|edit| !edit.text.trim().is_empty()),
                },
            };
            notices.push(AgentNoticeRow {
                target,
                agent_name: agent.name.clone(),
                body,
                delivery,
            });
        }
    }
    (!notices.is_empty()).then_some(notices)
}

// ---------------------------------------------------------------------------
// 3. agent_panel
// ---------------------------------------------------------------------------

fn sanitize_panel_diagnostic(raw: &str) -> Option<String> {
    let first_line = raw.lines().map(str::trim).find(|l| !l.is_empty())?;
    let cleaned: String =
        first_line.chars().filter(|ch| !ch.is_control()).collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| display(trimmed, 240))
}

fn project_versions(versions: &[Version]) -> Vec<AgentVersionRow> {
    versions
        .iter()
        .take(16)
        .map(|v| {
            let state = match v.state {
                VersionState::Active => "live",
                VersionState::Rejected { .. } => "failed",
                VersionState::Previous => "earlier",
            };
            AgentVersionRow {
                summary: display(&v.summary, 160),
                state,
                passed_tests: v.tests.iter().filter(|t| t.passed).count(),
                total_tests: v.tests.len(),
            }
        })
        .collect()
}

pub(crate) fn panel_agent(ws: &HeadlessWorkspace) -> Option<&Agent> {
    let Route::Run(run_id) = ws.route() else {
        return None;
    };
    if ws.synced.is_closed(run_id) {
        return None;
    }
    let live_run = ws.owned_run(run_id)?;
    ph::read_overview(ws)?.owner(live_run.owner)
}

fn capture_agent_panel(ws: &HeadlessWorkspace) -> Option<AgentPanelState> {
    let agent = panel_agent(ws)?;
    let waits = agent.waits_on_you();
    let versions = project_versions(&agent.versions);
    let sandbox_warning =
        agent.sandbox.as_deref().and_then(sanitize_panel_diagnostic);
    let broken_error = match &agent.status {
        AgentStatus::Broken { error, .. } => sanitize_panel_diagnostic(error),
        _ => None,
    };
    let model =
        display(agent.settings.model.as_deref().unwrap_or("Default"), 80);
    let effort = agent.settings.effort.as_str().to_owned();

    Some(AgentPanelState {
        agent: agent.id,
        agent_name: agent.name.clone(),
        status: status_str(&agent.status),
        status_label: agent.status.label(),
        model,
        effort,
        queued: agent.queued,
        waits,
        allowance: allowance_meter(agent),
        delivery: agent.status.delivery_control(),
        versions,
        sandbox_warning,
        broken_error,
    })
}

// ---------------------------------------------------------------------------
// 4. agent_wakes
// ---------------------------------------------------------------------------

pub(crate) fn agent_section(
    ws: &HeadlessWorkspace,
    section: AgentSection,
) -> Option<(AgentPlacement, &Agent)> {
    if let Some(params) =
        plugin_route_params(ws, AGENTS_PLUGIN, AGENTS_OVERVIEW_PAGE)
        && params.get(SECTION_PARAM).map(String::as_str)
            == Some(section.as_str())
    {
        let owner = params
            .get(heiko_ui_state::route::OWNER_PARAM)?
            .parse()
            .ok()?;
        return Some((
            AgentPlacement::FullPage,
            ph::read_overview(ws)?.owner(owner)?,
        ));
    }
    Some((AgentPlacement::InspectorPreview, panel_agent(ws)?))
}

fn scheduled_note(scheduled: &Scheduled) -> String {
    let mut text = String::new();
    if scheduled.action == TimerAction::Notify {
        text.push_str("Notify · ");
    }
    if let When::Repeat(cadence) = &scheduled.when {
        text.push_str(&cadence.label());
        text.push_str(" · ");
    }
    text.push_str(scheduled.note.as_str());
    text
}

fn capture_agent_wakes(
    state: &RuneShellState,
    ws: &HeadlessWorkspace,
) -> Option<AgentWakesState> {
    let (placement, agent) = agent_section(ws, AgentSection::Wakes)?;

    let total_count =
        agent.triggers.len().saturating_add(agent.scheduled.len());
    let (room, limit) = match placement {
        AgentPlacement::InspectorPreview => (22, 4),
        AgentPlacement::FullPage => (96, total_count),
    };
    let mut triggers = Vec::new();
    for t in agent.triggers.iter().take(limit) {
        triggers.push(AgentTriggerRow {
            name: display(&t.name, 80),
            kind_label: t.kind_label(),
            label: clipped(&t.label(&agent.name), room),
            connection: t.connection(),
            live: t.live(),
            next_check: t.next_check(),
            next_ms: t.next().map(secs_to_ms),
            last_ms: t.last.map(secs_to_ms),
            error: t.error().map(|e| display(e, 200)),
        });
    }

    let scheduled = agent
        .scheduled
        .iter()
        .take(limit - triggers.len())
        .map(|item| AgentScheduledRow {
            id: item.id,
            agent: agent.id,
            name: item.name.clone(),
            repeats: matches!(item.when, When::Repeat(_)),
            note: display(&scheduled_note(item), 240),
            cancellation: state.cancellations.get(&(agent.id, item.id)),
        })
        .collect();
    Some(AgentWakesState {
        placement,
        agent: agent.id,
        agent_name: agent.name.clone(),
        total_count,
        triggers,
        scheduled,
        can_go_back: ws.can_go_back(),
    })
}
