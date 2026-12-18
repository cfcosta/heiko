//! Direct-bridge `window.state` projection for the remaining shell-side
//! `heiko-agents` screens (`agents_overview`, `agents_notices`, `agent_panel`,
//! `agent_wakes`).

use std::collections::{BTreeMap, BTreeSet};

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    client_surface::strip_null_fields,
    points::{self, AtApp},
    tree::draft_key,
    wire_dto::agents::{
        AgentData,
        OverviewData,
        PLUGIN as AGENTS_PLUGIN,
        ScheduledData,
        StatusData,
        TriggerData,
        TriggerKindData,
        VersionData,
        WhenData,
    },
};
use heiko_ui_state::{
    route::Route,
    view::{Item, RunView},
    workspace::headless::HeadlessWorkspace,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    RuneShellState,
    plugins,
    shell::luau_root::{
        canonical_digest as digest,
        clipped,
        display_capped as display,
        plugin_helpers as ph,
    },
};

// ---------------------------------------------------------------------------
// Shared constants & helpers
// ---------------------------------------------------------------------------

pub(crate) const AGENTS_OVERVIEW_PAGE: &str = "agents";
pub(crate) const SECTION_PARAM: &str = "section";
pub(crate) const WAKES_SECTION: &str = "wakes";
pub(crate) const NOTICE_UI_NAMESPACE: &str = "heiko-agents-notices";
pub(crate) const WAKES_UI_NAMESPACE: &str = "heiko-agents-wakes";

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
pub(super) fn insert(state: &RuneShellState, map: &mut Map<String, Value>) {
    let (entries, notices_capture) = state.with_workspace(|ws| {
        (
            [
                ("agents_overview", capture_agents_overview(ws)),
                ("agent_panel", capture_agent_panel(ws)),
                ("agent_wakes", capture_agent_wakes(state, ws)),
            ],
            capture_agents_notices_workspace(state, ws),
        )
    });

    let agents_notices =
        notices_capture.map(|(surface, filter, overview, notices)| {
            let waiting_count =
                provider_waiting_count(state, &overview, filter.as_deref());
            json!({
                "revision": digest((surface, waiting_count, &notices)),
                "surface": surface,
                "waiting_count": waiting_count,
                "notices": notices,
            })
        });

    for (key, value) in entries
        .into_iter()
        .chain([("agents_notices", agents_notices)])
    {
        if let Some(val) = value {
            map.insert(key.to_owned(), strip_null_fields(val));
        }
    }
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

pub(crate) fn answer_input_id(agent: &str, notice_id: &str) -> String {
    format!("agent-answer-{agent}-{notice_id}")
}

fn status_str(status: &StatusData) -> &'static str {
    match status {
        StatusData::Working => "working",
        StatusData::Waiting => "waiting",
        StatusData::Paused => "paused",
        StatusData::AtCap => "at_cap",
        StatusData::Broken { .. } => "broken",
    }
}

fn allowance_meter(used_today: u64, cap_today: u64) -> (String, u32) {
    let share = ph::agent_used_share(used_today, cap_today);
    let lit = (share * ALLOWANCE_BARS as f32).round() as u32;
    (
        format!("{:.0}%", share * 100.0),
        if share > 0.0 { lit.max(1) } else { 0 },
    )
}

fn waits_on_you(agent: &AgentData, skip_blank_ids: bool) -> usize {
    let state_wait =
        matches!(agent.status, StatusData::AtCap | StatusData::Broken { .. });
    let count = if skip_blank_ids {
        agent
            .notices
            .iter()
            .filter(|n| !n.id.trim().is_empty())
            .count()
    } else {
        agent.notices.len()
    };
    count + usize::from(state_wait)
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
    project_id: Option<&str>,
    chat: Option<&str>,
) -> Option<String> {
    let project_id = project_id?;
    let chat = chat.map(str::trim).filter(|id| !id.is_empty())?;
    let run_id = RunId(chat.into());
    if ws.synced.closed.contains(&run_id)
        || ws
            .synced
            .runs
            .iter()
            .find(|r| r.id == run_id)
            .is_some_and(|r| r.project.as_str() != project_id)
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

fn capture_agents_overview(ws: &HeadlessWorkspace) -> Option<Value> {
    if !is_overview_route(ws) {
        return None;
    }
    let overview = ph::read_overview(ws).unwrap_or_default();
    let mut rows = Vec::with_capacity(overview.agents.len().min(64));
    let mut seen_ids = BTreeSet::new();
    let mut waits = 0usize;

    for agent in overview.agents.iter().take(64) {
        if agent.name.trim().is_empty() {
            continue;
        }
        let project_id = ph::find_agent_project(ws, &agent.name);
        let chat_run_id =
            live_chat_run(ws, project_id.as_deref(), agent.chat.as_deref());
        let status = status_str(&agent.status);
        let can_allow_more = status == "at_cap";
        waits = waits.saturating_add(waits_on_you(agent, false));

        let id = digest((project_id.as_deref(), agent.name.as_str()));
        if !seen_ids.insert(id.clone()) {
            continue;
        }
        let revision = digest((
            &id,
            &agent.name,
            &project_id,
            &chat_run_id,
            status,
            agent.used_today,
            agent.cap_today,
            agent.queued,
        ));
        let next_wake = agent
            .triggers
            .iter()
            .filter_map(|t| t.next)
            .chain(agent.scheduled.iter().map(|s| s.next))
            .min();
        let caption = match (&agent.status, next_wake) {
            (StatusData::Working, _) => Some(events_label(agent.queued)),
            (StatusData::Paused | StatusData::AtCap, _) => {
                Some(format!("{} waiting", events_label(agent.queued)))
            }
            (StatusData::Waiting, Some(_)) => Some("scheduled".to_owned()),
            _ => None,
        };
        let wakes: Vec<Value> = agent
            .triggers
            .iter()
            .take(8)
            .map(|t| {
                json!({
                    "kind": ph::agent_trigger_kind_label(&t.kind),
                    "label": display(&ph::agent_trigger_label(&t.kind), 120),
                    "error": t.error.is_some(),
                })
            })
            .collect();
        let (allowance_percent, allowance_lit) =
            allowance_meter(agent.used_today, agent.cap_today);
        let last_line = agent.last.as_ref().map(|l| display(&l.line, 160));
        let last_at_ms = agent.last.as_ref().map(|l| secs_to_ms(l.at));

        rows.push(json!({
            "id": id,
            "revision": revision,
            "name": display(&agent.name, 80),
            "purpose": display(&agent.purpose, 240),
            "status": status,
            "status_label": ph::agent_status_label(&agent.status),
            "caption": caption,
            "sandbox_warning": agent.sandbox.as_deref().map(|w| display(w, 200)),
            "wakes": wakes,
            "last_line": last_line,
            "last_at_ms": last_at_ms,
            "allowance_percent": allowance_percent,
            "allowance_lit": allowance_lit,
            "allowance_total": ALLOWANCE_BARS,
            "allowance_hot": can_allow_more,
            "project_id": project_id,
            "chat_run_id": chat_run_id,
            "has_chat": project_id.is_some() && chat_run_id.is_some(),
            "can_allow_more": can_allow_more,
        }));
    }

    let total = rows.len();
    Some(json!({
        "revision": digest((total, waits, &rows)),
        "total": total,
        "waits": waits,
        "can_create": true,
        "has_needs_you": waits > 0,
        "rows": rows,
    }))
}

// ---------------------------------------------------------------------------
// 2. agents_notices
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct NoticeLocalState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pending_request: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}

pub(crate) fn notice_state_key(agent: &str, notice_id: &str) -> String {
    format!("notice_state:{agent}\u{1f}{notice_id}")
}

pub(crate) fn read_notice_draft(
    state: &RuneShellState,
    ws: &HeadlessWorkspace,
    agent: &str,
    notice_id: &str,
) -> String {
    let input_key = answer_input_id(agent, notice_id);
    if let Some(edit) = state.plugin_inputs.get(&input_key) {
        return edit.text.clone();
    }
    let dkey = draft_key(&input_key);
    ph::local_ui_get_raw(state, AGENTS_PLUGIN, &dkey)
        .or_else(|| ws.synced.ui_state.of(AGENTS_PLUGIN).get(&dkey))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

pub(crate) fn notice_surface_and_filter(
    ws: &HeadlessWorkspace,
    overview: &OverviewData,
) -> Option<(&'static str, Option<String>)> {
    if is_overview_route(ws) {
        return Some(("overview", None));
    }
    match ws.route() {
        Route::Inbox { done: false, .. } => {
            let filter = ws
                .active_project_id()
                .and_then(|p| ph::project_agent_name(ws, p.as_str()));
            Some(("inbox", filter))
        }
        Route::Run(run_id) => {
            let run_str = run_id.0.as_ref();
            overview
                .agents
                .iter()
                .find(|a| a.chat.as_deref() == Some(run_str))
                .map(|a| a.name.clone())
                .or_else(|| {
                    ws.synced.runs.iter().find(|r| r.id == *run_id).and_then(
                        |r| ph::project_agent_name(ws, r.project.as_str()),
                    )
                })
                .map(|n| ("inspector", Some(n)))
        }
        _ => None,
    }
}

fn provider_waiting_count(
    state: &RuneShellState,
    overview: &OverviewData,
    agent_filter: Option<&str>,
) -> usize {
    if let Some((_, waiting)) =
        plugins::contributions_by(state, points::WAITING, &AtApp)
            .into_iter()
            .find(|(owner, _)| *owner == AGENTS_PLUGIN)
    {
        return waiting
            .groups
            .iter()
            .filter(|g| agent_filter.is_none_or(|f| g.name == f))
            .map(|g| g.items.len())
            .sum();
    }
    overview
        .agents
        .iter()
        .filter(|a| agent_filter.is_none_or(|f| a.name == f))
        .map(|a| {
            a.notices.len() + usize::from(matches!(a.status, StatusData::AtCap))
        })
        .sum()
}

fn capture_agents_notices_workspace(
    state: &RuneShellState,
    ws: &HeadlessWorkspace,
) -> Option<(&'static str, Option<String>, OverviewData, Vec<Value>)> {
    let overview = ph::read_overview(ws)?;
    let (surface, agent_filter) = notice_surface_and_filter(ws, &overview)?;
    let mut seen = BTreeSet::new();
    let mut notices = Vec::new();

    for agent in &overview.agents {
        if agent.name.trim().is_empty()
            || agent_filter.as_deref().is_some_and(|f| agent.name != f)
        {
            continue;
        }
        for notice in &agent.notices {
            if notices.len() >= 32 {
                break;
            }
            if notice.id.trim().is_empty()
                || !seen.insert((agent.name.clone(), notice.id.clone()))
            {
                continue;
            }
            let (kind, choices) = match &notice.choices {
                None => ("note", Vec::new()),
                Some(c) if !c.is_empty() => {
                    ("choices", c.iter().take(8).cloned().collect())
                }
                Some(_) => ("free_text", Vec::new()),
            };
            let local: NoticeLocalState = ph::local_ui_get_or_default(
                state,
                NOTICE_UI_NAMESPACE,
                &notice_state_key(&agent.name, &notice.id),
            );
            let pending = local.pending_request.is_some();
            let draft = if kind == "free_text" {
                read_notice_draft(state, ws, &agent.name, &notice.id)
            } else {
                String::new()
            };
            let text = display(&notice.text, 512);
            let at_ms = secs_to_ms(notice.at);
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
            notices.push(json!({
                "agent": agent.name,
                "notice_id": notice.id,
                "revision": revision,
                "kind": kind,
                "text": text,
                "at_ms": at_ms,
                "choices": choices,
                "draft": draft,
                "pending": pending,
                "error": local.error,
                "input_key": answer_input_id(&agent.name, &notice.id),
            }));
        }
    }

    Some((surface, agent_filter, overview, notices))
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

fn parse_event_card(text: &str) -> Option<Value> {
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
            events.push(json!({
                "kind": kind,
                "trigger": display(trigger, 80),
                "id": display(id, 120),
                "data_preview": data_preview,
                "time": display(time, 32),
            }));
        }
    }
    (parsed == count)
        .then(|| json!({ "count": count, "span": display(span, 64), "events": events }))
}

fn project_versions(versions: &[VersionData]) -> Vec<Value> {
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
            json!({
                "commit_short": v.commit.chars().take(8).collect::<String>(),
                "summary": display(&v.summary, 160),
                "state": state,
                "passed_tests": v.tests.iter().filter(|t| t.passed).count(),
                "total_tests": v.tests.len(),
            })
        })
        .collect()
}

pub(crate) fn live_panel_run_and_agent(
    ws: &HeadlessWorkspace,
) -> Option<(&RunView, AgentData)> {
    let Route::Run(run_id) = ws.route() else {
        return None;
    };
    if ws.synced.closed.contains(run_id) {
        return None;
    }
    let live_run = ws.synced.runs.iter().find(|r| r.id == *run_id)?;
    let agent_name = ph::project_agent_name(ws, live_run.project.as_str())?;
    let run_str = run_id.0.as_ref();
    let agent = ph::read_overview(ws)?.agents.into_iter().find(|entry| {
        entry.name == agent_name && entry.chat.as_deref() == Some(run_str)
    })?;
    Some((live_run, agent))
}

fn capture_agent_panel(ws: &HeadlessWorkspace) -> Option<Value> {
    let (live_run, agent) = live_panel_run_and_agent(ws)?;
    let run_str = live_run.id.0.as_ref();
    let status = status_str(&agent.status);
    let paused = status == "paused";
    let (allowance_percent, allowance_lit) =
        allowance_meter(agent.used_today, agent.cap_today);
    let waits = waits_on_you(&agent, true);
    let versions = project_versions(&agent.versions);
    let mut latest_events: Vec<Value> = live_run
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
        StatusData::Broken { error } => sanitize_panel_diagnostic(error),
        _ => None,
    };
    let model = display(&agent.model, 80);
    let effort = display(&agent.effort, 32);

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

    Some(json!({
        "revision": revision,
        "run_id": run_str,
        "agent": agent.name,
        "status": status,
        "status_label": ph::agent_status_label(&agent.status),
        "model": model,
        "effort": effort,
        "queued": agent.queued,
        "waits": waits,
        "allowance_percent": allowance_percent,
        "allowance_lit": allowance_lit,
        "allowance_total": ALLOWANCE_BARS,
        "can_pause": !paused,
        "can_resume": paused,
        "can_allow_more": status == "at_cap",
        "can_open_details": true,
        "versions": versions,
        "latest_events": latest_events,
        "sandbox_warning": sandbox_warning,
        "broken_error": broken_error,
    }))
}

// ---------------------------------------------------------------------------
// 4. agent_wakes
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WakeConfirmState {
    pub(crate) agent: String,
    pub(crate) name: String,
    pub(crate) revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WakePendingItemState {
    pub(crate) pending_request: String,
}

pub(crate) fn wake_confirm_key(agent: &str) -> String {
    format!("confirm:{agent}")
}

pub(crate) fn wake_pending_item_key(agent: &str, name: &str) -> String {
    format!("pending_item:{agent}\u{1f}{name}")
}

pub(crate) fn wakes_active_placement(
    ws: &HeadlessWorkspace,
    overview: &OverviewData,
) -> Option<(&'static str, String, String)> {
    if let Some(params) =
        plugin_route_params(ws, AGENTS_PLUGIN, AGENTS_OVERVIEW_PAGE)
        && params.get(SECTION_PARAM).map(String::as_str) == Some(WAKES_SECTION)
    {
        let project_id = params.get("project")?.as_str();
        let agent_name = ph::project_agent_name(ws, project_id)?;
        return overview
            .agents
            .iter()
            .any(|a| a.name == agent_name)
            .then(|| ("full_page", agent_name, project_id.to_owned()));
    }
    let Route::Run(run_id) = ws.route() else {
        return None;
    };
    let run_str = run_id.0.as_ref();
    if let Some(agent) = overview
        .agents
        .iter()
        .find(|a| a.chat.as_deref() == Some(run_str))
    {
        let project_id = ws
            .synced
            .runs
            .iter()
            .find(|r| r.id == *run_id)
            .map(|r| r.project.as_str().to_owned())
            .or_else(|| ph::find_agent_project(ws, &agent.name))
            .unwrap_or_default();
        return Some(("inspector_preview", agent.name.clone(), project_id));
    }
    let run = ws.synced.runs.iter().find(|r| r.id == *run_id)?;
    let project_id = run.project.as_str();
    let agent_name = ph::project_agent_name(ws, project_id)?;
    overview
        .agents
        .iter()
        .any(|a| a.name == agent_name)
        .then(|| ("inspector_preview", agent_name, project_id.to_owned()))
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

pub(crate) fn scheduled_note(scheduled: &ScheduledData) -> Option<String> {
    let repeating = scheduled
        .when
        .as_ref()
        .filter(|w| !matches!(w, WhenData::Once { .. }))
        .map(|w| match w {
            WhenData::Once { .. } => "once".to_owned(),
            WhenData::Every { every } => format!("every {every}"),
            WhenData::Daily { at, days } if days.is_empty() => at.clone(),
            WhenData::Daily { at, days } => format!("{at} {}", days.join(" ")),
        });
    let text = match (repeating, scheduled.note.trim().is_empty()) {
        (Some(w), true) => w,
        (Some(w), false) => format!("{w} · {}", scheduled.note),
        (None, true) => String::new(),
        (None, false) => scheduled.note.clone(),
    };
    (!text.is_empty()).then_some(text)
}

pub(crate) fn scheduled_row_revision(
    agent_name: &str,
    item: &ScheduledData,
    pending: bool,
) -> (bool, i64, Option<String>, String) {
    let repeats = item
        .when
        .as_ref()
        .is_some_and(|w| !matches!(w, WhenData::Once { .. }));
    let next_ms = secs_to_ms(item.next);
    let note = scheduled_note(item).map(|t| display(&t, 240));
    let rev =
        digest((agent_name, &item.name, repeats, next_ms, &note, pending));
    (repeats, next_ms, note, rev)
}

fn capture_agent_wakes(
    state: &RuneShellState,
    ws: &HeadlessWorkspace,
) -> Option<Value> {
    let overview = ph::read_overview(ws)?;
    let (placement, agent_name, project_id) =
        wakes_active_placement(ws, &overview)?;
    let agent = overview.agents.iter().find(|e| e.name == agent_name)?;

    let total_count =
        agent.triggers.len().saturating_add(agent.scheduled.len());
    let (room, preview_limit) = if placement == "inspector_preview" {
        (22, 4)
    } else {
        (96, 64)
    };

    let mut remaining = preview_limit;
    let (mut triggers, mut seen_t) = (Vec::new(), BTreeSet::new());
    for t in agent.triggers.iter().take(32) {
        if remaining == 0 {
            break;
        }
        if t.name.trim().is_empty() || !seen_t.insert(t.name.as_str()) {
            continue;
        }
        remaining -= 1;
        triggers.push(json!({
            "name": display(&t.name, 80),
            "kind_label": ph::agent_trigger_kind_label(&t.kind),
            "label": clipped(&ph::agent_trigger_label(&t.kind), room),
            "connection": trigger_connection(t),
            "live": t.live,
            "next_ms": t.next.map(secs_to_ms),
            "last_ms": t.last.map(secs_to_ms),
            "error": t.error.as_deref().map(|e| display(e, 200)),
        }));
    }

    let confirm_state = ph::local_ui_get::<WakeConfirmState>(
        state,
        WAKES_UI_NAMESPACE,
        &wake_confirm_key(&agent.name),
    )
    .filter(|c| c.agent == agent.name);
    let (mut scheduled, mut seen_s, mut confirming) =
        (Vec::new(), BTreeSet::new(), None);
    for item in agent.scheduled.iter().take(32) {
        if remaining == 0 {
            break;
        }
        if item.name.trim().is_empty() || !seen_s.insert(item.name.as_str()) {
            continue;
        }
        remaining -= 1;
        let pending = ph::local_ui_get::<WakePendingItemState>(
            state,
            WAKES_UI_NAMESPACE,
            &wake_pending_item_key(&agent.name, &item.name),
        )
        .is_some();
        let (repeats, next_ms, note, rev) =
            scheduled_row_revision(&agent.name, item, pending);
        if confirming.is_none()
            && !pending
            && confirm_state
                .as_ref()
                .is_some_and(|c| c.name == item.name && c.revision == rev)
        {
            confirming = Some(item.name.clone());
        }
        scheduled.push(json!({
            "agent": agent.name,
            "name": item.name,
            "revision": rev,
            "repeats": repeats,
            "next_ms": next_ms,
            "note": note,
            "pending": pending,
        }));
    }

    let can_open_full =
        placement == "inspector_preview" && !project_id.is_empty();
    let can_go_back = placement == "full_page" && ws.can_go_back();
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

    Some(json!({
        "revision": revision,
        "placement": placement,
        "agent": agent.name,
        "project_id": project_id,
        "total_count": total_count,
        "preview_limit": preview_limit,
        "triggers": triggers,
        "scheduled": scheduled,
        "confirming": confirming,
        "can_open_full": can_open_full,
        "can_go_back": can_go_back,
    }))
}
