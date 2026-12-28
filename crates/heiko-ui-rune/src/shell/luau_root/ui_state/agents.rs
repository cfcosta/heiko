//! Direct-bridge `window.state` projection for the remaining shell-side
//! `heiko-agents` screens (`agents_overview`, `agents_notices`, `agent_panel`,
//! `agent_wakes`).

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::bridge::state::agents::{
    AgentEventCard,
    AgentEventEntry,
    AgentNoticeRow,
    AgentOverviewRow,
    AgentPanelState,
    AgentScheduledRow,
    AgentTriggerRow,
    AgentVersionRow,
    AgentWakeChip,
    AgentWakesState,
    AgentsNoticesState,
    AgentsOverviewState,
    NoticeBody,
    NoticeTarget,
    WakePlacement,
};
use heiko_ui_plugin::agents::{
    Agent,
    AgentId,
    NAME as AGENTS_PLUGIN,
    NoticeKind,
    Overview,
    Scheduled,
    Status as AgentStatus,
    Version,
    When,
};
use heiko_ui_state::{
    route::Route,
    view::{Item, RunView},
    workspace::headless::HeadlessWorkspace,
};
use serde_json::{Map, Value};

use super::insert_opt;
use crate::{
    RuneShellState,
    shell::luau_root::{
        canonical_digest as digest,
        clipped,
        display_capped as display,
        plugin_helpers as ph,
    },
    state::submission::{Save, Status},
};

// ---------------------------------------------------------------------------
// Shared constants & helpers
// ---------------------------------------------------------------------------

pub(crate) const AGENTS_OVERVIEW_PAGE: &str = "agents";
pub(crate) const SECTION_PARAM: &str = "section";
pub(crate) const WAKES_SECTION: &str = "wakes";

const ALLOWANCE_BARS: u32 = 12;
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

/// Inserts direct-bridge state keys for Agents into `window.state`.
pub(super) fn insert(
    state: &RuneShellState,
    map: &mut Map<String, Value>,
) -> Vec<NoticeTarget> {
    let (overview, panel, wakes, notices_capture) =
        state.with_workspace(|ws| {
            (
                capture_agents_overview(ws),
                capture_agent_panel(ws),
                capture_agent_wakes(state, ws),
                capture_agents_notices_workspace(state, ws),
            )
        });

    insert_opt(map, "agents_overview", overview);
    insert_opt(map, "agent_panel", panel);
    insert_opt(map, "agent_wakes", wakes);
    let mut fields = Vec::new();
    if let Some(notices) = notices_capture {
        fields.extend(notices.notices.iter().filter_map(|row| {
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

fn allowance_meter(share: f32) -> (String, u32) {
    let lit = (share * ALLOWANCE_BARS as f32).round() as u32;
    (
        format!("{:.0}%", share * 100.0),
        if share > 0.0 { lit.max(1) } else { 0 },
    )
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
    project_id: heiko_ui_plugin::OwnerId,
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
            .is_none_or(|r| r.project != project_id)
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
        let owner = agent.id.scope();
        let chat_run_id = live_chat_run(ws, owner, agent.chat.as_deref());
        let status = status_str(&agent.status);
        let can_allow_more = status == "at_cap";
        waits = waits.saturating_add(agent.waits_on_you());

        let id = agent.id.to_string();
        let revision = digest((
            &id,
            &agent.name,
            &chat_run_id,
            status,
            agent.used_today,
            agent.cap_today,
            agent.queued,
        ));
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
                label: display(&t.label(), 120),
                error: t.error.is_some(),
            })
            .collect();
        let (allowance_percent, allowance_lit) =
            allowance_meter(agent.used_share());
        let last_line = agent.last.as_ref().map(|l| display(&l.line, 160));
        let last_at_ms = agent.last.as_ref().map(|l| secs_to_ms(l.at));
        let has_chat = chat_run_id.is_some();

        rows.push(AgentOverviewRow {
            id,
            revision,
            name: display(&agent.name, 80),
            purpose: display(&agent.purpose, 240),
            status,
            status_label: agent.status.label(),
            caption,
            sandbox_warning: agent.sandbox.as_deref().map(|w| display(w, 200)),
            wakes,
            last_line,
            last_at_ms,
            allowance_percent,
            allowance_lit,
            allowance_total: ALLOWANCE_BARS,
            allowance_hot: can_allow_more,
            has_chat,
            can_allow_more,
        });
    }

    let total = rows.len();
    Some(AgentsOverviewState {
        revision: digest((total, waits, &rows)),
        total,
        waits,
        can_create: true,
        has_needs_you: waits > 0,
        rows,
    })
}

// ---------------------------------------------------------------------------
// 2. agents_notices
// ---------------------------------------------------------------------------

fn notice_surface(
    ws: &HeadlessWorkspace,
) -> Option<(&'static str, Option<AgentId>)> {
    if let Some(params) =
        plugin_route_params(ws, AGENTS_PLUGIN, AGENTS_OVERVIEW_PAGE)
        && !params.contains_key(SECTION_PARAM)
    {
        let agent =
            params.get("agent").map(|id| id.parse()).transpose().ok()?;
        return Some(("overview", agent));
    }
    match ws.route() {
        Route::Inbox { done: false, .. } => Some(("inbox", ws.project.agent())),
        Route::Run(id) => {
            Some(("inspector", Some(ws.owned_run(id)?.project.agent()?)))
        }
        _ => None,
    }
}

pub(crate) fn live_notice(
    state: &RuneShellState,
    target: NoticeTarget,
) -> Option<NoticeKind> {
    if state.notice_saves.get(&target).is_some_and(Save::pending) {
        return None;
    }
    state.with_workspace(|ws| {
        let (_, agent) = notice_surface(ws)?;
        if agent.is_some_and(|id| id != target.agent) {
            return None;
        }
        let author = ph::read_overview(ws)?.owner(target.agent.scope())?;
        Some(
            author
                .notices
                .iter()
                .find(|n| n.id == target.notice_id)?
                .kind
                .clone(),
        )
    })
}

fn capture_agents_notices_workspace(
    state: &RuneShellState,
    ws: &HeadlessWorkspace,
) -> Option<AgentsNoticesState> {
    let (surface, filter) = notice_surface(ws)?;
    let overview = ph::read_overview(ws)?;
    let mut waiting_count = 0;
    let mut notices = Vec::new();
    for agent in overview
        .agents
        .iter()
        .filter(|a| filter.is_none_or(|id| id == a.id))
    {
        waiting_count += agent.waits_on_you();
        for notice in &agent.notices {
            let target = NoticeTarget {
                agent: agent.id,
                notice_id: notice.id,
            };
            let (pending, error) =
                match state.notice_saves.get(&target).map(|s| &s.status) {
                    Some(Status::Pending { .. }) => (true, None),
                    Some(Status::Failed(reason)) => {
                        (false, Some(display(reason, 240)))
                    }
                    None => (false, None),
                };
            let body = match &notice.kind {
                NoticeKind::Note => NoticeBody::Note,
                NoticeKind::Choices { choices } => NoticeBody::Choices {
                    choices: choices.as_slice().to_vec(),
                },
                NoticeKind::FreeText => NoticeBody::FreeText {
                    can_submit: state
                        .plugin_inputs
                        .get(&target.input_key())
                        .is_some_and(|edit| !edit.text.trim().is_empty()),
                },
            };
            notices.push(AgentNoticeRow {
                target,
                agent_name: agent.name.clone(),
                text: notice.text.clone(),
                body,
                pending,
                error,
            });
        }
    }
    Some(AgentsNoticesState {
        surface,
        waiting_count,
        notices,
    })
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

fn parse_event_card(text: &str) -> Option<AgentEventCard> {
    let mut lines = text.lines();
    let header = lines
        .next()?
        .strip_prefix("[events · ")?
        .strip_suffix(']')?;
    let (count_str, span) = header.split_once(" · ")?;
    let count: usize = count_str.parse().ok()?;
    let mut parsed = 0usize;
    let mut events = Vec::with_capacity(count.min(16));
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
        if events.len() < 16 {
            let data_preview = if data.is_empty() || data == "null" {
                String::new()
            } else {
                let single: String =
                    data.chars().filter(|ch| !ch.is_control()).collect();
                display(single.trim(), 200)
            };
            events.push(AgentEventEntry {
                kind: kind.to_owned(),
                trigger: display(trigger, 80),
                id: display(id, 120),
                data_preview,
                time: display(time, 32),
            });
        }
    }
    (parsed == count).then(|| AgentEventCard {
        count,
        span: display(span, 64),
        events,
    })
}

fn project_versions(versions: &[Version]) -> Vec<AgentVersionRow> {
    versions
        .iter()
        .take(16)
        .map(|v| {
            let state = if v.live {
                "live"
            } else if v.error.is_some() {
                "failed"
            } else {
                "earlier"
            };
            AgentVersionRow {
                commit_short: v.commit.chars().take(8).collect(),
                summary: display(&v.summary, 160),
                state,
                passed_tests: v.tests.iter().filter(|t| t.passed).count(),
                total_tests: v.tests.len(),
            }
        })
        .collect()
}

pub(crate) fn live_panel_run_and_agent(
    ws: &HeadlessWorkspace,
) -> Option<(&RunView, &Agent)> {
    let Route::Run(run_id) = ws.route() else {
        return None;
    };
    if ws.synced.is_closed(run_id) {
        return None;
    }
    let live_run = ws.owned_run(run_id)?;
    let agent = ph::read_overview(ws)?.owner(live_run.project)?;
    Some((live_run, agent))
}

fn capture_agent_panel(ws: &HeadlessWorkspace) -> Option<AgentPanelState> {
    let (live_run, agent) = live_panel_run_and_agent(ws)?;
    let run_str = live_run.id.0.as_ref();
    let status = status_str(&agent.status);
    let paused = status == "paused";
    let (allowance_percent, allowance_lit) =
        allowance_meter(agent.used_share());
    let waits = agent.waits_on_you();
    let versions = project_versions(&agent.versions);
    let mut latest_events: Vec<AgentEventCard> = live_run
        .items
        .iter()
        .filter_map(|item| match item {
            Item::User(body) => parse_event_card(body),
            _ => None,
        })
        .collect();
    if latest_events.len() > 8 {
        latest_events.drain(..latest_events.len() - 8);
    }
    let sandbox_warning =
        agent.sandbox.as_deref().and_then(sanitize_panel_diagnostic);
    let broken_error = match &agent.status {
        AgentStatus::Broken { error } => sanitize_panel_diagnostic(error),
        _ => None,
    };
    let model =
        display(agent.settings.model.as_deref().unwrap_or("Default"), 80);
    let effort = agent.settings.effort.as_str().to_owned();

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

    Some(AgentPanelState {
        revision,
        run_id: run_str.to_owned(),
        agent: agent.id.to_string(),
        agent_name: agent.name.clone(),
        status,
        status_label: agent.status.label(),
        model,
        effort,
        queued: agent.queued,
        waits,
        allowance_percent,
        allowance_lit,
        allowance_total: ALLOWANCE_BARS,
        can_pause: !paused,
        can_resume: paused,
        can_allow_more: status == "at_cap",
        can_open_details: true,
        versions,
        latest_events,
        sandbox_warning,
        broken_error,
    })
}

// ---------------------------------------------------------------------------
// 4. agent_wakes
// ---------------------------------------------------------------------------

pub(crate) fn wakes_active_placement<'a>(
    ws: &HeadlessWorkspace,
    overview: &'a Overview,
) -> Option<(WakePlacement, &'a Agent)> {
    if let Some(params) =
        plugin_route_params(ws, AGENTS_PLUGIN, AGENTS_OVERVIEW_PAGE)
        && params.get(SECTION_PARAM).map(String::as_str) == Some(WAKES_SECTION)
    {
        let scope = params
            .get(heiko_ui_state::route::PROJECT_PARAM)?
            .parse()
            .ok()?;
        return Some((WakePlacement::FullPage, overview.owner(scope)?));
    }
    let Route::Run(id) = ws.route() else {
        return None;
    };
    Some((
        WakePlacement::InspectorPreview,
        overview.owner(ws.owned_run(id)?.project)?,
    ))
}

pub(crate) fn scheduled_note(scheduled: &Scheduled) -> Option<String> {
    let repeating = match &scheduled.when {
        When::Once => None,
        When::Repeat(cadence) => Some(cadence.label()),
    };
    let text = match (repeating, scheduled.note.trim().is_empty()) {
        (Some(w), true) => w,
        (Some(w), false) => format!("{w} · {}", scheduled.note),
        (None, true) => String::new(),
        (None, false) => scheduled.note.clone(),
    };
    match scheduled.action {
        heiko_ui_plugin::agents::TimerAction::Notify => {
            Some(format!("Notify · {text}"))
        }
        heiko_ui_plugin::agents::TimerAction::Wake => {
            (!text.is_empty()).then_some(text)
        }
    }
}

fn capture_agent_wakes(
    state: &RuneShellState,
    ws: &HeadlessWorkspace,
) -> Option<AgentWakesState> {
    let overview = ph::read_overview(ws)?;
    let (placement, agent) = wakes_active_placement(ws, overview)?;

    let total_count =
        agent.triggers.len().saturating_add(agent.scheduled.len());
    let (room, limit) = match placement {
        WakePlacement::InspectorPreview => (22, 4),
        WakePlacement::FullPage => (96, total_count),
    };
    let mut triggers = Vec::new();
    for t in agent.triggers.iter().take(limit) {
        triggers.push(AgentTriggerRow {
            name: display(&t.name, 80),
            kind_label: t.kind_label(),
            label: clipped(&t.label(), room),
            connection: t.connection(),
            live: t.live,
            next_ms: t.next.map(secs_to_ms),
            last_ms: t.last.map(secs_to_ms),
            error: t.error.as_deref().map(|e| display(e, 200)),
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
            note: scheduled_note(item).map(|text| display(&text, 240)),
            cancellation: state
                .cancellations
                .get(&(agent.id, item.id))
                .cloned(),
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
