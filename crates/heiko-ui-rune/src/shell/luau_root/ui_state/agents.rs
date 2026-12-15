//! Direct-bridge `window.state` projection for the Agents, MCP, Direnv, and
//! Plugin Details screens.

use std::collections::{BTreeMap, BTreeSet};

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    ENTRY,
    points::{self, AtApp},
    tree::draft_key,
    wire_dto::{
        agents::{
            self as dto_agents,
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
        direnv::{
            DirenvProjectData,
            DirenvRecord,
            DirenvRunState,
            DirenvStoredSettings,
        },
        mcp::{McpServerRow, parse_mcp_tool_name},
    },
};
use heiko_ui_state::{
    plugins::registry,
    route::{PROJECT_PARAM, Route},
    view::{Item, RunView, ToolCard as StateToolCard},
    workspace::headless::{HeadlessWorkspace, SelectedRun},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    RuneShellState,
    plugins::{self, plugin_input_key},
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as display,
        plugin_helpers as ph,
    },
};

// ---------------------------------------------------------------------------
// Shared constants & helpers
// ---------------------------------------------------------------------------

pub(crate) const AGENTS_OVERVIEW_PAGE: &str = "agents";
pub(crate) const AGENTS_SETTINGS_PAGE: &str = "settings";
pub(crate) const SECTION_PARAM: &str = "section";
pub(crate) const WAKES_SECTION: &str = "wakes";
pub(crate) const NOTICE_UI_NAMESPACE: &str = "heiko-agents-notices";
pub(crate) const WAKES_UI_NAMESPACE: &str = "heiko-agents-wakes";
pub(crate) const PLUGIN_DETAILS_UI_NAMESPACE: &str = "heiko-luau-plugins-ui";
pub(crate) const PLUGIN_DETAILS_EXPANDED_KEY: &str = "expanded_tests";
pub(crate) const LUAU_PLUGINS_MANAGER: &str = "heiko-luau-plugins";
pub(crate) const LUAU_PLUGINS_PAGE: &str = "luau-plugins";
pub(crate) const PACKAGE_ID_PARAM: &str = "package_id";
pub(crate) const MCP_PLUGIN: &str = "heiko-mcp";
pub(crate) const MCP_SERVERS_PAGE: &str = "servers";
pub(crate) const DIRENV_PLUGIN: &str = "heiko-direnv";
pub(crate) const DIRENV_SETTINGS_PAGE: &str = "settings";
pub(crate) const DIRENV_UI_NAMESPACE: &str = "heiko-direnv-contributions";
pub(crate) const DIRENV_ACTIVE_REVIEW_KEY: &str = "active_review";

pub(crate) const EFFORTS: [&str; 3] = ["low", "medium", "high"];
pub(crate) const CAPS: [u64; 5] =
    [250_000, 500_000, 1_000_000, 2_000_000, 5_000_000];
pub(crate) const WINDOWS: [(u64, &str); 4] =
    [(10, "10 s"), (30, "30 s"), (60, "1 min"), (300, "5 min")];

const ALLOWANCE_BARS: u32 = 12;
const NEEDS_AUTH: &str = "needs-auth";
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

/// Inserts direct-bridge state keys for Agents, MCP, Direnv, and Plugin
/// Details into `window.state`.
pub(super) fn insert(state: &RuneShellState, map: &mut Map<String, Value>) {
    let (entries, notices_capture) = state.with_workspace(|ws| {
        let selected = ws.selected_client_run();
        (
            [
                ("agents_overview", capture_agents_overview(ws)),
                ("agent_panel", capture_agent_panel(ws)),
                ("agent_wakes", capture_agent_wakes(state, ws)),
                ("agent_settings", capture_agent_settings(ws)),
                ("mcp_editor", capture_mcp_editor(state, ws)),
                ("mcp_actions", capture_mcp_actions(state, ws)),
                (
                    "mcp_contributions",
                    capture_mcp_contributions(state, ws, &selected),
                ),
                ("direnv_settings", capture_direnv_settings(ws)),
                (
                    "direnv_contributions",
                    capture_direnv_contributions(state, ws),
                ),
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

    for (key, value) in entries.into_iter().chain([
        ("agents_notices", agents_notices),
        ("plugin_details", capture_plugin_details(state)),
    ]) {
        if let Some(val) = value {
            map.insert(key.to_owned(), strip_null_fields(val));
        }
    }
}

fn strip_null_fields(value: Value) -> Value {
    match value {
        Value::Object(obj) => Value::Object(
            obj.into_iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k, strip_null_fields(v)))
                .collect(),
        ),
        Value::Array(items) => {
            Value::Array(items.into_iter().map(strip_null_fields).collect())
        }
        other => other,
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

pub(crate) fn non_empty_param(
    params: &BTreeMap<String, String>,
    key: &str,
) -> Option<String> {
    params.get(key).filter(|v| !v.is_empty()).cloned()
}

fn json_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn json_bool(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn json_arr<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

pub(crate) fn valid_server_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(crate) fn is_valid_entry_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Pure-Rust SHA-256 hex digest matching `heiko-mcp`'s `entry_hash(entry)`.
pub(crate) fn mcp_entry_hash(entry: &Value) -> String {
    sha256_hex(entry.to_string().as_bytes())
}

#[rustfmt::skip]
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    msg.resize(msg.len() + (56usize.wrapping_sub(msg.len()) & 63), 0);
    msg.extend_from_slice(&((data.len() as u64).wrapping_mul(8)).to_be_bytes());
    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, &b) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(b);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let t1 = hh.wrapping_add(s1).wrapping_add((e & f) ^ ((!e) & g)).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let t2 = s0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
            (hh, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(t1), c, b, a, t1.wrapping_add(t2));
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    h.into_iter().fold(String::with_capacity(64), |mut out, word| {
        use std::fmt::Write as _;
        let _ = write!(out, "{word:08x}");
        out
    })
}

pub(crate) fn answer_input_id(agent: &str, notice_id: &str) -> String {
    format!("agent-answer-{agent}-{notice_id}")
}

pub(crate) fn envrc_content_digest(
    project_id: &str,
    repo: &str,
    envrc: &str,
) -> String {
    digest((project_id, repo, envrc))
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
        let last_at_ms = agent.last.as_ref().map(|l| l.at.saturating_mul(1000));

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

fn clipped(text: &str, room: usize) -> String {
    let clean = display(text, room.saturating_mul(4));
    if clean.chars().count() <= room {
        return clean;
    }
    let mut cut: String = clean.chars().take(room.saturating_sub(1)).collect();
    cut.push('…');
    cut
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
    let next_ms = item.next.saturating_mul(1000);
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
            "next_ms": t.next.map(|s| s.saturating_mul(1000)),
            "last_ms": t.last.map(|s| s.saturating_mul(1000)),
            "error": t.error.as_deref().map(|e| display(e, 200)),
        }));
    }

    let (mut scheduled, mut meta, mut seen_s) =
        (Vec::new(), Vec::new(), BTreeSet::new());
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
        meta.push((item.name.as_str(), rev.clone(), pending));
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

    let confirming = ph::local_ui_get::<WakeConfirmState>(
        state,
        WAKES_UI_NAMESPACE,
        &wake_confirm_key(&agent.name),
    )
    .and_then(|c| {
        (c.agent == agent.name)
            .then(|| {
                meta.iter()
                    .find(|(n, rev, pend)| {
                        *n == c.name && rev == &c.revision && !*pend
                    })
                    .map(|(n, _, _)| (*n).to_owned())
            })
            .flatten()
    });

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

// ---------------------------------------------------------------------------
// 5. agent_settings
// ---------------------------------------------------------------------------

pub(crate) fn agent_settings_models(
    overview: Option<&Value>,
) -> (Vec<String>, String) {
    let mut seen = BTreeSet::new();
    let live: Vec<String> = overview
        .map(|d| json_arr(d, "models"))
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|id| !id.is_empty() && seen.insert((*id).to_owned()))
        .map(str::to_owned)
        .collect();
    let models = if !live.is_empty() {
        live
    } else {
        heiko_ai::model::plan_models()
            .into_iter()
            .map(|p| p.id.clone())
            .collect()
    };
    let default_model = overview
        .and_then(|d| json_str(d, "default_model"))
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let plan = heiko_ai::model::plan_models();
            plan.iter()
                .find(|m| {
                    heiko_ai::model::family_version(&m.id)
                        .is_some_and(|(family, _)| family == "luna")
                })
                .or(plan.first())
                .map_or_else(|| "gpt-6-luna".to_owned(), |m| m.id.clone())
        });
    (models, default_model)
}

fn setting_row(
    field: &str,
    label: &str,
    caption: &str,
    choices: impl IntoIterator<Item = (String, String, bool)>,
) -> Value {
    let choices: Vec<Value> = choices
        .into_iter()
        .map(|(v, l, active)| json!({ "id": v, "label": l, "value": v, "active": active }))
        .collect();
    json!({ "field": field, "label": label, "caption": caption, "choices": choices })
}

fn capture_agent_settings(ws: &HeadlessWorkspace) -> Option<Value> {
    let params = plugin_route_params(ws, AGENTS_PLUGIN, AGENTS_SETTINGS_PAGE)?;
    let scope_project = non_empty_param(params, PROJECT_PARAM);
    let (stored, _, error) =
        ph::catalog_settings_in::<dto_agents::StoredSettings>(
            ws,
            AGENTS_PLUGIN,
            scope_project.as_deref(),
            "Stored agent settings could not be read; showing defaults.",
        );
    let (models, default_model) =
        agent_settings_models(ph::catalog_plugin_data_raw(ws, AGENTS_PLUGIN));
    let picked_model = stored.model.clone().unwrap_or(default_model);
    let picked_effort = stored.effort.as_deref().unwrap_or("low");

    let rows = vec![
        setting_row(
            "model",
            "Model",
            "What its turns run on.",
            models.into_iter().map(|id| {
                let active = id == picked_model;
                let label = display(&id, 200);
                (id, label, active)
            }),
        ),
        setting_row(
            "effort",
            "Effort",
            "How hard each turn thinks.",
            EFFORTS
                .into_iter()
                .map(|e| (e.to_owned(), e.to_owned(), e == picked_effort)),
        ),
        setting_row(
            "daily_cap",
            "Most it may use a day",
            "At the cap it stops until tomorrow, or until you allow more.",
            CAPS.into_iter().map(|cap| {
                let label = if cap >= 1_000_000 && cap.is_multiple_of(1_000_000)
                {
                    format!("{}M", cap / 1_000_000)
                } else {
                    heiko_ui_data::format::tokens(cap)
                };
                (cap.to_string(), label, cap == stored.daily_cap)
            }),
        ),
        setting_row(
            "window_secs",
            "Gather events for",
            "An event waits this long for others, so a burst is one turn.",
            WINDOWS.into_iter().map(|(s, l)| {
                (s.to_string(), l.to_owned(), s == stored.window_secs)
            }),
        ),
    ];

    Some(json!({
        "revision": digest((&scope_project, &rows, &error)),
        "scope_project": scope_project,
        "rows": rows,
        "error": error,
    }))
}

// ---------------------------------------------------------------------------
// 6. plugin_details
// ---------------------------------------------------------------------------

pub(crate) fn plugin_entry_id(entry: &Value) -> String {
    digest((
        json_str(entry, "name").unwrap_or_default(),
        json_str(entry, "version").unwrap_or_default(),
    ))
}

fn is_private_path(token: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "/home/",
        "/Users/",
        "/root/",
        "/tmp/",
        "/var/",
        "/etc/",
        "/private/",
        "~/",
        "file://",
        "\\\\",
    ];
    let clean = token.trim_matches(|c: char| {
        matches!(
            c,
            '`' | '"' | '\'' | '(' | ')' | '[' | ']' | ',' | ';' | ':'
        )
    });
    PREFIXES.iter().any(|p| clean.starts_with(p))
        || (clean.len() >= 3
            && clean.as_bytes()[0].is_ascii_alphabetic()
            && clean.as_bytes()[1] == b':'
            && matches!(clean.as_bytes()[2], b'\\' | b'/'))
}

fn sanitize_plugin_diagnostic(raw: &str, limit: usize) -> String {
    const SRC_PREFIXES: &[&str] = &[
        "```",
        "local ",
        "function ",
        "return heiko.plugin",
        "heiko.plugin",
        "require(",
    ];
    let mut kept = Vec::new();
    let mut in_fence = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        let is_src = trimmed == "end"
            || SRC_PREFIXES.iter().any(|p| trimmed.starts_with(p));
        if in_fence || trimmed.is_empty() || is_src {
            continue;
        }
        let mut cleaned = String::with_capacity(trimmed.len());
        let mut rest = trimmed;
        while let Some(start) = rest.find("[string \"") {
            cleaned.push_str(&rest[..start]);
            cleaned.push_str("[plugin]");
            let after = &rest[start + "[string \"".len()..];
            rest = after.find("\"]").map_or("", |end| &after[end + 2..]);
        }
        cleaned.push_str(rest);
        let redacted = cleaned
            .split_whitespace()
            .map(|t| {
                if is_private_path(t) {
                    "[redacted-path]"
                } else {
                    t
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        if !redacted.is_empty() {
            kept.push(redacted);
        }
    }
    let joined = kept.join(" ");
    if joined.is_empty() && !raw.trim().is_empty() {
        "Diagnostic details redacted.".to_owned()
    } else {
        display(&joined, limit)
    }
}

fn is_own_folder(plugin: &str, folder: &str) -> bool {
    !plugin.is_empty()
        && !folder.split(['/', '\\']).any(|s| matches!(s, "." | ".."))
        && [format!("data/{plugin}"), format!("repository/{plugin}")]
            .iter()
            .any(|own| {
                folder == own.as_str()
                    || folder
                        .strip_prefix(own.as_str())
                        .is_some_and(|r| r.starts_with('/'))
            })
}

fn folder_words(folder: &str) -> String {
    let under =
        |r: &str| folder.strip_prefix(r).and_then(|s| s.strip_prefix('/'));
    match folder {
        "workspace" => "reading the run's workspace".to_owned(),
        "package" => "reading its own package".to_owned(),
        "skills" => "reading your skills folder".to_owned(),
        "data" => "reading heiko's data folder".to_owned(),
        "repository" => "reading heiko's folder for the repository".to_owned(),
        _ if under("package").is_some() => "reading its own package".to_owned(),
        _ if under("data").is_some() => format!(
            "reading `{}` in heiko's data folder",
            display(under("data").unwrap(), 80)
        ),
        _ if under("repository").is_some() => format!(
            "reading `{}` in heiko's folder for the repository",
            display(under("repository").unwrap(), 80)
        ),
        _ if is_private_path(folder) => {
            "reading files in [redacted-path]".to_owned()
        }
        _ => format!("reading files in `{}`", display(folder, 80)),
    }
}

fn steps_in_from_json(decl: &Value) -> Vec<String> {
    let mut seams = Vec::new();
    let named = |key: &str| {
        json_arr(decl, key)
            .iter()
            .filter_map(|v| json_str(v, "name"))
            .map(|n| display(n, 80))
    };
    seams.extend(named("tools").map(|n| format!("the {n} tool")));
    if let Some(hooks) = decl.get("hooks").and_then(Value::as_object) {
        for (field, label) in [
            ("start", "as a run starts"),
            ("before_tool", "before each call"),
            ("before_request", "before each model request"),
            ("after_tool_result", "after each tool result"),
            ("rewrite_context", "rewriting context"),
            ("rewritten", "after context is rewritten"),
            ("before_stop", "before a run stops"),
            ("turn_end", "as a turn ends"),
            ("on_event", "on run events"),
            ("run_end", "as a run ends"),
            ("view", "in the run's view"),
            ("app", "across the app"),
            ("models", "on the Models screen"),
            ("recover", "on startup recovery"),
        ] {
            if hooks.get(field).and_then(Value::as_bool).unwrap_or(false) {
                seams.push(label.to_owned());
            }
        }
    }
    seams.extend(named("commands").map(|n| format!("the /{n} command")));
    if json_bool(decl, "listed_commands") {
        seams.push("listing slash commands".to_owned());
    }
    seams.extend(named("jobs").map(|n| format!("the {n} job")));
    seams.extend(
        json_arr(decl, "fills")
            .iter()
            .filter_map(Value::as_str)
            .map(|s| format!("filling {}", display(s, 80))),
    );
    if let Some(keys) = decl.get("keys").and_then(Value::as_object) {
        seams
            .extend(keys.keys().map(|k| format!("the {} key", display(k, 40))));
    }
    seams.truncate(32);
    seams
}

fn reaches_from_json(decl: &Value, plugin: &str) -> Vec<String> {
    let Some(uses) = decl.get("uses").and_then(Value::as_object) else {
        return Vec::new();
    };
    let flag = |k: &str| uses.get(k).and_then(Value::as_bool).unwrap_or(false);
    let strs = |k: &str| {
        uses.get(k)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
    };
    let mut out: Vec<String> = strs("tools")
        .map(|t| format!("the `{}` tool", display(t, 80)))
        .collect();
    for (k, l) in [
        ("archive", "files of what it cuts"),
        ("decide", "The decider"),
        ("infer", "`infer`"),
        ("store", "a store of its own"),
        ("transcript", "reading the run's conversation"),
    ] {
        if flag(k) {
            out.push(l.into());
        }
    }
    out.extend(strs("files").map(folder_words));
    out.extend(
        strs("writes")
            .filter(|f| !is_own_folder(plugin, f))
            .map(|f| folder_words(f).replacen("reading", "writing", 1)),
    );
    for (k, l) in [
        ("chats", "waking chats"),
        ("agents", "reaching autonomous agents"),
    ] {
        if flag(k) {
            out.push(l.into());
        }
    }
    out.extend(
        strs("network").map(|h| format!("reaching `{}`", display(h, 120))),
    );
    out.extend(
        strs("secrets").map(|s| format!("the secret `{}`", display(s, 80))),
    );
    out.truncate(32);
    out
}

fn project_package_summary(
    entry: &Value,
) -> Option<(Value, String, &'static str)> {
    let name = json_str(entry, "name")?.trim();
    if name.is_empty() {
        return None;
    }
    let description = sanitize_plugin_diagnostic(
        json_str(entry, "description").unwrap_or_default(),
        180,
    );
    let version = json_str(entry, "version")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| display(v, 64));
    let (standing, standing_label) =
        match entry.get("standing").and_then(|s| json_str(s, "state")) {
            Some("active") => ("active", "active"),
            Some("failing") => ("failing", "tests failing"),
            Some("disabled") => ("disabled", "disabled"),
            _ => ("broken", "does not load"),
        };
    let keeps_earlier = json_bool(entry, "keeps_earlier");
    let built_in = json_bool(entry, "built_in");
    let overrides_built_in = json_bool(entry, "overrides_built_in");
    let tests = json_arr(entry, "tests");
    let total_tests = tests.len();
    let passed_tests = tests.iter().filter(|t| json_bool(t, "passed")).count();
    let failed_tests = total_tests.saturating_sub(passed_tests);
    let id = plugin_entry_id(entry);
    let revision = digest((
        &id,
        name,
        &description,
        &version,
        standing,
        keeps_earlier,
        overrides_built_in,
        built_in,
        passed_tests,
        failed_tests,
    ));
    Some((
        json!({
            "id": id,
            "revision": revision,
            "name": display(name, 128),
            "description": description,
            "version": version,
            "standing": standing,
            "standing_label": standing_label,
            "keeps_earlier": keeps_earlier,
            "overrides_built_in": overrides_built_in,
            "built_in": built_in,
            "passed_tests": passed_tests,
            "failed_tests": failed_tests,
            "total_tests": total_tests,
        }),
        name.to_owned(),
        standing,
    ))
}

fn capture_plugin_details(state: &RuneShellState) -> Option<Value> {
    let expanded_tests: BTreeSet<String> = ph::local_ui_get_or_default(
        state,
        PLUGIN_DETAILS_UI_NAMESPACE,
        PLUGIN_DETAILS_EXPANDED_KEY,
    );
    let (mut view, pending_settings) = state.with_workspace(|ws| {
        let params =
            plugin_route_params(ws, LUAU_PLUGINS_MANAGER, LUAU_PLUGINS_PAGE)?;
        if params.contains_key("page") {
            return None;
        }
        let managed = ph::catalog_plugin_data_raw(ws, LUAU_PLUGINS_MANAGER);
        let raw_entries = managed.map(|d| json_arr(d, "plugins")).unwrap_or(&[]);
        let req_entry = params.get(ENTRY).map(String::as_str);
        let req_id = params.get(PACKAGE_ID_PARAM).map(String::as_str);

        if let Some(entry_name) = req_entry
            && raw_entries.iter().find(|e| {
                json_str(e, "name") == Some(entry_name)
                    && req_id.is_none_or(|w| plugin_entry_id(e) == w)
            }).is_some_and(|f| {
                f.get("app")
                    .and_then(|a| a.get("page"))
                    .is_some_and(|p| !p.is_null())
            })
        {
            return None;
        }

        let overview_error = managed
            .and_then(|d| json_str(d, "error"))
            .filter(|err| !err.trim().is_empty())
            .map(|err| sanitize_plugin_diagnostic(err, 240));

        let (mut packages, mut active, mut failing, mut disabled) =
            (Vec::new(), 0usize, 0usize, 0usize);
        let mut matched_raw: Option<(&Value, Value, String)> = None;

        for entry in raw_entries.iter().take(64) {
            let Some((summary, name, standing)) =
                project_package_summary(entry)
            else {
                continue;
            };
            match standing {
                "active" => active += 1,
                "failing" | "broken" => failing += 1,
                "disabled" => disabled += 1,
                _ => {}
            }
            let id = summary["id"].as_str().unwrap_or_default();
            if let Some(entry_name) = req_entry
                && matched_raw.is_none()
                && name == entry_name
                && req_id.is_none_or(|w| id == w)
            {
                matched_raw = Some((entry, summary.clone(), name));
            }
            packages.push(summary);
        }

        let mut pending_settings = None;
        let detail = req_entry.map(|entry_name| {
            let Some((raw, summary, summary_name)) = matched_raw else {
                return json!({
                    "package": Value::Null,
                    "broken_error": Value::Null,
                    "steps_in": [],
                    "reaches": [],
                    "tests": [],
                    "has_settings_slot": false,
                    "missing_entry": display(entry_name, 128),
                });
            };
            let broken_error = raw
                .get("standing")
                .filter(|s| json_str(s, "state") == Some("broken"))
                .and_then(|s| json_str(s, "error"))
                .filter(|e| !e.trim().is_empty())
                .map(|e| sanitize_plugin_diagnostic(e, 320));
            let decl = raw.get("declaration");
            let pkg_id = summary["id"].as_str().unwrap_or_default();
            let tests: Vec<Value> = json_arr(raw, "tests")
                .iter()
                .take(128)
                .enumerate()
                .map(|(index, t)| {
                    let raw_file = json_str(t, "file").unwrap_or_default().trim();
                    let file = if is_private_path(raw_file) {
                        display(
                            raw_file
                                .rsplit(['/', '\\'])
                                .next()
                                .filter(|p| !p.is_empty())
                                .unwrap_or("[redacted-path]"),
                            128,
                        )
                    } else {
                        display(raw_file, 128)
                    };
                    let name =
                        display(json_str(t, "name").unwrap_or_default(), 160);
                    let error = json_str(t, "error")
                        .filter(|e| !e.trim().is_empty())
                        .map(|e| sanitize_plugin_diagnostic(e, 320));
                    let id = digest((pkg_id, index, &file, &name));
                    json!({
                        "id": id,
                        "file": file,
                        "name": name,
                        "passed": json_bool(t, "passed"),
                        "error": error,
                        "expanded": expanded_tests.contains(&id),
                    })
                })
                .collect();

            if decl.and_then(|d| d.get("settings")).is_some_and(|v| !v.is_null())
                || decl
                    .and_then(|d| d.get("uses"))
                    .is_some_and(|u| !json_arr(u, "secrets").is_empty())
            {
                let mut sp = params.clone();
                sp.insert(ENTRY.to_owned(), summary_name.clone());
                pending_settings = Some(sp);
            }

            json!({
                "package": summary,
                "broken_error": broken_error,
                "steps_in": decl.map(steps_in_from_json).unwrap_or_default(),
                "reaches": decl.map(|d| reaches_from_json(d, &summary_name)).unwrap_or_default(),
                "tests": tests,
                "has_settings_slot": false,
                "missing_entry": Value::Null,
            })
        });

        let total = packages.len();
        let revision = digest((
            "heiko-plugins",
            &overview_error,
            &packages,
            &detail,
            req_entry,
            req_id,
        ));
        Some((
            json!({
                "revision": revision,
                "repo_label": "heiko-plugins",
                "overview_error": overview_error,
                "total": total,
                "active_count": active,
                "failing_count": failing,
                "disabled_count": disabled,
                "packages": packages,
                "detail": detail,
            }),
            pending_settings,
        ))
    })?;

    if let Some(settings_params) = pending_settings
        && let Some(erased) = registry().get(LUAU_PLUGINS_MANAGER)
        && plugins::with_plugin(
            state,
            erased.as_ref(),
            None,
            &settings_params,
            |p, env| p.draw_settings(env),
        )
        .0
        .is_some()
        && let Some(detail) =
            view.get_mut("detail").and_then(Value::as_object_mut)
    {
        detail.insert("has_settings_slot".to_owned(), Value::Bool(true));
    }

    Some(view)
}

// ---------------------------------------------------------------------------
// 7 & 8. mcp_editor & mcp_actions
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum McpScope {
    Global,
    Project { project: String },
}

impl McpScope {
    pub(crate) fn from_project(project: Option<String>) -> Self {
        project.map_or(Self::Global, |project| Self::Project { project })
    }

    pub(crate) fn key_suffix(&self) -> String {
        match self {
            Self::Global => "global".to_owned(),
            Self::Project { project } => format!("project.{project}"),
        }
    }

    pub(crate) fn project(&self) -> Option<&str> {
        match self {
            Self::Global => None,
            Self::Project { project } => Some(project.as_str()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum McpEditorMode {
    Add,
    Edit { name: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum McpSavePhase {
    #[default]
    Idle,
    Confirming,
    Saving {
        request_id: String,
        submitted_version: u64,
    },
    Saved,
    Rejected {
        message: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum McpValidationState {
    #[default]
    Unchecked,
    Valid,
    Invalid {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct McpPendingSave {
    pub(crate) window_id: String,
    pub(crate) scope: McpScope,
    pub(crate) request_id: String,
    pub(crate) submitted_version: u64,
    pub(crate) abandoned: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct McpScopedEditorState {
    pub(crate) mode: Option<McpEditorMode>,
    pub(crate) draft_version: u64,
    pub(crate) initial_digest: String,
    pub(crate) phase: McpSavePhase,
    pub(crate) request_token: Option<String>,
    pub(crate) validation: McpValidationState,
    pub(crate) validation_error: Option<String>,
    pub(crate) pending_save: Option<McpPendingSave>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct McpPendingRemoval {
    pub(crate) server_id: String,
    pub(crate) name: String,
    pub(crate) scope: McpScope,
    pub(crate) entry_hash: String,
    pub(crate) revision: String,
}

pub(crate) fn mcp_route_project(
    state: &RuneShellState,
    ws: &HeadlessWorkspace,
) -> Option<Option<String>> {
    let params = plugin_route_params(ws, MCP_PLUGIN, MCP_SERVERS_PAGE)?;
    let manage_available = !state.phone_preview
        && !cfg!(any(target_os = "android", target_os = "ios"))
        && state.remote_connection().is_none();
    if manage_available && params.get("manage").is_some_and(|v| v == "true") {
        return None;
    }
    Some(non_empty_param(params, "project"))
}

pub(crate) fn mcp_scoped_plugin_data<'a>(
    state: &RuneShellState,
    ws: &'a HeadlessWorkspace,
    project: Option<&str>,
) -> Option<&'a Value> {
    if ph::plugin_scope_denied(state, ws, MCP_PLUGIN) {
        return None;
    }
    let catalog = &ws.synced.catalog;
    match project {
        None => catalog.plugin_data.get(MCP_PLUGIN).map(|v| v.json()),
        Some(project) => {
            let row = catalog
                .listed_projects()
                .find(|r| r.id.as_str() == project)?;
            if ws.active_project_id().as_ref().map(|p| p.as_str())
                != Some(project)
            {
                return None;
            }
            row.plugins.get(MCP_PLUGIN).map(|v| v.json())
        }
    }
}

pub(crate) fn mcp_editor_state_key(scope: &McpScope) -> String {
    format!("client-mcp-editor.{}", scope.key_suffix())
}

pub(crate) fn mcp_name_input_key(scope: &McpScope) -> String {
    plugin_input_key(
        MCP_PLUGIN,
        &format!("client-mcp-name.{}", scope.key_suffix()),
        true,
    )
}

pub(crate) fn mcp_entry_input_key(scope: &McpScope) -> String {
    plugin_input_key(
        MCP_PLUGIN,
        &format!("client-mcp-entry.{}", scope.key_suffix()),
        true,
    )
}

pub(crate) fn mcp_removal_transient_key(scope: &McpScope) -> String {
    format!("client-mcp-actions-removing.{}", scope.key_suffix())
}

fn capture_mcp_editor(
    state: &RuneShellState,
    ws: &HeadlessWorkspace,
) -> Option<Value> {
    let scope = McpScope::from_project(mcp_route_project(state, ws)?);
    let data = mcp_scoped_plugin_data(state, ws, scope.project());
    if let Some(project) = scope.project()
        && data.is_none()
    {
        let listed = ws
            .synced
            .catalog
            .listed_projects()
            .any(|row| row.id.as_str() == project);
        let active = ws.active_project_id();
        if !listed || active.as_ref().map(|p| p.as_str()) != Some(project) {
            return None;
        }
    }

    let window_id = ws.replica().to_string();
    let offline = state.remote_connection() == Some(false);
    let mut editable_servers: Vec<String> = data
        .map(|d| json_arr(d, "servers"))
        .unwrap_or(&[])
        .iter()
        .filter(|r| json_str(r, "defined") == Some("settings"))
        .filter_map(|r| json_str(r, "name"))
        .filter(|n| valid_server_name(n))
        .map(str::to_owned)
        .collect();
    editable_servers.sort_unstable();
    editable_servers.dedup();
    editable_servers.truncate(64);

    let scoped: McpScopedEditorState = ph::local_ui_get_or_default(
        state,
        MCP_PLUGIN,
        &mcp_editor_state_key(&scope),
    );
    let dirty = scoped.mode.is_some() && {
        let name = ph::plugin_input_text(state, &mcp_name_input_key(&scope));
        let entry = ph::plugin_input_text(state, &mcp_entry_input_key(&scope));
        digest((name.as_str(), entry.as_str())) != scoped.initial_digest
    };
    let native_editor_slot = scoped
        .mode
        .is_some()
        .then(|| "native/mcp-editor-entry".to_owned());

    let revision = digest((
        &window_id,
        &scope,
        &scoped.mode,
        scoped.draft_version,
        dirty,
        offline,
        &scoped.validation,
        &scoped.validation_error,
        &scoped.phase,
        &scoped.request_token,
        &native_editor_slot,
        &editable_servers,
    ));

    Some(json!({
        "window_id": window_id,
        "scope": scope,
        "revision": revision,
        "mode": scoped.mode,
        "draft_version": scoped.draft_version,
        "dirty": dirty,
        "offline": offline,
        "validation": scoped.validation,
        "validation_error": scoped.validation_error,
        "phase": scoped.phase,
        "request_token": scoped.request_token,
        "native_editor_slot": native_editor_slot,
        "editable_servers": editable_servers,
    }))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct McpRowCaps {
    pub(crate) server_id: String,
    pub(crate) name: String,
    pub(crate) scope: McpScope,
    pub(crate) can_remove: bool,
    pub(crate) entry_hash: String,
    pub(crate) enabled: bool,
    pub(crate) signed_in: bool,
    pub(crate) can_toggle: bool,
    pub(crate) can_connect: bool,
    pub(crate) can_authorize: bool,
}

pub(crate) fn mcp_action_rows(
    state: &RuneShellState,
    ws: &HeadlessWorkspace,
    scope: &McpScope,
    offline: bool,
) -> Vec<McpRowCaps> {
    let Some(raw) = mcp_scoped_plugin_data(state, ws, scope.project()) else {
        return Vec::new();
    };
    let Some(servers) = raw["servers"].as_array() else {
        return Vec::new();
    };
    if servers.len().saturating_add(json_arr(raw, "pending").len()) > 128 {
        return Vec::new();
    }
    let in_project = matches!(scope, McpScope::Project { .. });
    let mut rows: Vec<McpRowCaps> = servers
        .iter()
        .filter_map(|raw_row| {
            let row: McpServerRow =
                serde_json::from_value(raw_row.clone()).ok()?;
            let defined = row.defined.as_deref();
            if !valid_server_name(&row.name)
                || !matches!(defined, Some("repo" | "settings" | "user") | None)
            {
                return None;
            }
            let inherited = in_project && defined != Some("repo");
            let hash = (defined == Some("settings") && !inherited)
                .then(|| {
                    row.entry
                        .as_ref()
                        .filter(|v| !v.is_null())
                        .map(mcp_entry_hash)
                })
                .flatten()
                .unwrap_or_default();
            let off = row.off.as_deref();
            let toggle_locked = off == Some("entry")
                || (in_project && off == Some("everywhere"));
            Some(McpRowCaps {
                server_id: format!("configured/{}", row.name),
                name: row.name,
                scope: scope.clone(),
                can_remove: !offline
                    && defined == Some("settings")
                    && !inherited
                    && is_valid_entry_hash(&hash),
                entry_hash: hash,
                enabled: row.enabled,
                signed_in: row.auth.as_ref().is_some_and(|a| a.signed_in),
                can_toggle: !offline && !toggle_locked,
                can_connect: !offline && row.enabled,
                can_authorize: !offline
                    && row.enabled
                    && row.state.as_deref() == Some(NEEDS_AUTH)
                    && row.auth.is_some(),
            })
        })
        .collect();
    rows.sort_unstable_by(|a, b| {
        a.name.cmp(&b.name).then(a.server_id.cmp(&b.server_id))
    });
    rows.dedup_by(|a, b| a.server_id == b.server_id);
    rows
}

fn capture_mcp_actions(
    state: &RuneShellState,
    ws: &HeadlessWorkspace,
) -> Option<Value> {
    let scope = McpScope::from_project(mcp_route_project(state, ws)?);
    let offline = state.remote_connection() == Some(false);
    let rows = mcp_action_rows(state, ws, &scope, offline);
    let rows_revision = digest((&scope, offline, &rows));
    let pending_removal = ph::local_ui_get::<McpPendingRemoval>(
        state,
        MCP_PLUGIN,
        &mcp_removal_transient_key(&scope),
    )
    .filter(|p| {
        p.scope == scope
            && is_valid_entry_hash(&p.entry_hash)
            && rows.iter().any(|r| {
                r.server_id == p.server_id
                    && r.name == p.name
                    && r.scope == scope
                    && r.entry_hash == p.entry_hash
            })
    });
    Some(json!({
        "scope": scope,
        "revision": digest((&rows_revision, &pending_removal)),
        "offline": offline,
        "rows": rows,
        "pending_removal": pending_removal,
    }))
}

// ---------------------------------------------------------------------------
// 9. mcp_contributions
// ---------------------------------------------------------------------------

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "env"
            | "headers"
            | "auth"
            | "bearer"
            | "cookie"
            | "set-cookie"
            | "credentials"
            | "credential"
            | "private_key"
            | "x-api-key"
    ) || [
        "secret",
        "token",
        "password",
        "passwd",
        "api_key",
        "apikey",
        "authorization",
        "credential",
        "private_key",
        "cookie",
    ]
    .iter()
    .any(|n| lower.contains(n))
        || lower.ends_with("_key")
        || lower.ends_with("-key")
}

/// Strips URL userinfo (`user:pass@`), query strings, and fragments from HTTP
/// URLs, and redacts inline secret assignments in stdio command strings.
fn sanitize_mcp_transport(transport: &str) -> String {
    let trimmed = transport.trim();
    if let Some((scheme, rest)) = trimmed
        .strip_prefix("https://")
        .map(|r| ("https://", r))
        .or_else(|| trimmed.strip_prefix("http://").map(|r| ("http://", r)))
    {
        let without_query = rest.split(['?', '#']).next().unwrap_or_default();
        let (authority, path) = match without_query.find('/') {
            Some(idx) => (&without_query[..idx], &without_query[idx..]),
            None => (without_query, ""),
        };
        let host = authority
            .rsplit_once('@')
            .map_or(authority, |(_, host)| host);
        return format!("{scheme}{host}{path}");
    }
    redact_inline_secrets(trimmed)
}

/// Redacts inline credential patterns (`Bearer ...`, `Basic ...`,
/// `Authorization: ...`, `SECRET_KEY=...`, `--token=...`,
/// `https://user:pass@host?token=...`) in display text.
fn redact_inline_secrets(input: &str) -> String {
    let mut out_lines = Vec::new();
    for line in input.lines() {
        let mut tokens = Vec::new();
        let mut skip_next = false;
        for raw_token in line.split_whitespace() {
            if skip_next {
                let lower = raw_token.to_ascii_lowercase();
                tokens.push("[redacted]".to_owned());
                skip_next =
                    matches!(lower.as_str(), "bearer" | "basic" | "token");
                continue;
            }
            let lower = raw_token.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "bearer" | "basic" | "authorization:" | "x-api-key:"
            ) {
                tokens.push(raw_token.to_owned());
                skip_next = true;
                continue;
            }
            if raw_token.starts_with("http://")
                || raw_token.starts_with("https://")
            {
                tokens.push(sanitize_mcp_transport(raw_token));
                continue;
            }
            if let Some((lhs, _rhs)) = raw_token.split_once('=') {
                let key = lhs.trim_start_matches('-');
                if is_sensitive_key(key) {
                    tokens.push(format!("{lhs}=[redacted]"));
                    continue;
                }
            }
            if let Some(flag) = raw_token.strip_prefix("--")
                && is_sensitive_key(flag)
            {
                tokens.push(raw_token.to_owned());
                skip_next = true;
                continue;
            }
            tokens.push(raw_token.to_owned());
        }
        out_lines.push(tokens.join(" "));
    }
    out_lines.join("\n")
}

fn sanitize_mcp_text(raw: &str, max_bytes: usize) -> (String, bool) {
    let cleaned: String = raw
        .chars()
        .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
        .collect();
    let redacted = redact_inline_secrets(&cleaned);
    if redacted.len() <= max_bytes {
        return (redacted, false);
    }
    let cut = redacted.floor_char_boundary(max_bytes);
    (redacted[..cut].to_owned(), true)
}

fn sanitize_mcp_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(k, _)| !is_sensitive_key(k))
                .map(|(k, v)| (k.clone(), sanitize_mcp_value(v)))
                .collect(),
        ),
        Value::Array(items) => {
            Value::Array(items.iter().map(sanitize_mcp_value).collect())
        }
        Value::String(s) => Value::String(redact_inline_secrets(s)),
        other => other.clone(),
    }
}

fn project_mcp_status(raw: &Value) -> Option<Value> {
    let servers = json_arr(raw, "servers");
    let pending = json_arr(raw, "pending");
    if servers.is_empty() && pending.is_empty() {
        return None;
    }
    let count = |s: &str| {
        servers
            .iter()
            .filter(|r| json_str(r, "state") == Some(s))
            .count()
    };
    let (connected, sign_in, failed) =
        (count("connected"), count(NEEDS_AUTH), count("failed"));
    let tone = if !pending.is_empty() || sign_in > 0 {
        "warn"
    } else if failed > 0 {
        "danger"
    } else {
        "quiet"
    };
    let mut parts = vec![match servers.len() {
        0 => "no servers".to_owned(),
        1 => "1 server".to_owned(),
        n => format!("{n} servers"),
    }];
    if json_bool(raw, "started") && !servers.is_empty() {
        parts.push(format!("{connected} connected"));
    }
    for (n, verb) in [(sign_in, "sign-in"), (pending.len(), "approval")] {
        if n == 1 {
            parts.push(format!("1 needs {verb}"));
        } else if n > 1 {
            parts.push(format!("{n} need {verb}"));
        }
    }
    Some(
        json!({ "owner": MCP_PLUGIN, "state": parts.join(" · "), "tone": tone }),
    )
}

fn project_mcp_inbox(project: &str, raw: &Value) -> Vec<Value> {
    let (mut items, mut seen) = (Vec::new(), BTreeSet::new());
    for row in json_arr(raw, "pending") {
        if items.len() >= 32 {
            break;
        }
        if json_bool(row, "later") {
            continue;
        }
        let Some(server) =
            json_str(row, "name").filter(|n| valid_server_name(n))
        else {
            continue;
        };
        let Some(hash) = json_str(row, "hash").filter(|h| !h.is_empty()) else {
            continue;
        };
        let item_id = format!("server:{server}:{hash}");
        if !seen.insert(item_id.clone()) {
            continue;
        }
        let transport = display(
            &sanitize_mcp_transport(
                json_str(row, "transport").unwrap_or_default(),
            ),
            200,
        );
        let entry = row.get("entry").unwrap_or(&Value::Null);
        let entry_preview = if entry.is_null() {
            String::new()
        } else {
            let s = serde_json::to_string(&sanitize_mcp_value(entry))
                .unwrap_or_default();
            sanitize_mcp_text(&s, 240).0
        };
        items.push(json!({
            "item_id": item_id,
            "project": project,
            "server": server,
            "repo": display(json_str(row, "repo").unwrap_or_default(), 120),
            "transport": transport,
            "entry_preview": entry_preview,
            "hash": hash,
            "prompt": format!("The project's .heiko/mcp.json wants to start {server}"),
        }));
    }
    items
}

struct ListedToolMeta {
    server: String,
    tool: String,
    annotations: Value,
}

fn project_mcp_tool_card(
    card: &StateToolCard,
    live_server_ids: &BTreeMap<String, String>,
    listed_tools: &BTreeMap<String, ListedToolMeta>,
) -> Value {
    let parsed = parse_mcp_tool_name(&card.tool);
    let listed = listed_tools.get(&card.tool);
    let result = card.data.result.as_ref();
    let details = result.and_then(|r| r.details.as_ref());
    let detail_str =
        |k: &str| details.and_then(|d| json_str(d, k)).map(str::to_owned);

    let server = parsed
        .map(|(s, _)| s.to_owned())
        .or_else(|| listed.map(|m| m.server.clone()))
        .or_else(|| detail_str("server"))
        .unwrap_or_default();
    let tool = listed
        .filter(|m| m.server == server && !m.tool.is_empty())
        .map(|m| m.tool.clone())
        .or_else(|| {
            detail_str("tool").filter(|_| {
                detail_str("server")
                    .as_deref()
                    .is_none_or(|ds| ds == server)
            })
        })
        .or_else(|| parsed.map(|(_, t)| t.to_owned()))
        .unwrap_or_else(|| card.tool.clone());
    let server_id =
        live_server_ids.get(&server).cloned().unwrap_or_else(|| {
            format!(
                "withdrawn/{}",
                if server.is_empty() {
                    "unknown"
                } else {
                    &server
                }
            )
        });
    let subject = match (server.is_empty(), tool.is_empty()) {
        (false, false) => format!("{server} · {tool}"),
        (false, true) => server.clone(),
        (true, false) => tool.clone(),
        (true, true) => card.tool.clone(),
    };
    let annotations = details
        .and_then(|d| d.get("annotations"))
        .filter(|v| v.is_object())
        .or_else(|| {
            listed
                .filter(|m| m.server == server)
                .map(|m| &m.annotations)
        })
        .unwrap_or(&Value::Null);
    let hints: Vec<Value> = [
        ("readOnlyHint", "read-only", "good"),
        ("destructiveHint", "destructive", "bad"),
        ("idempotentHint", "idempotent", "neutral"),
        ("openWorldHint", "open world", "neutral"),
    ]
    .into_iter()
    .filter(|(k, _, _)| json_bool(annotations, k))
    .map(|(_, label, tone)| json!({ "label": label, "tone": tone }))
    .collect();

    let failed = result.filter(|r| r.error).map(|r| {
        sanitize_mcp_text(r.text.lines().next().unwrap_or_default(), 240).0
    });
    let structured = details
        .and_then(|d| d.get("structuredContent"))
        .map(sanitize_mcp_value)
        .map(|s| serde_json::to_string_pretty(&s).unwrap_or_default());

    let err_or = |ok: &'static str| if failed.is_some() { "error" } else { ok };
    let (body_kind, preview, pairs, truncated) = if let Some(text) = structured
    {
        let (safe, trunc) = sanitize_mcp_text(&text, 1024);
        (err_or("structured"), safe, Vec::new(), trunc)
    } else if let Some(res) = result.filter(|r| !r.text.is_empty()) {
        let (safe, trunc) = sanitize_mcp_text(&res.text, 1024);
        (
            if res.error { "error" } else { "text" },
            safe,
            Vec::new(),
            trunc,
        )
    } else if result.is_none()
        && let Some(p) = card.data.partial.as_deref().filter(|s| !s.is_empty())
    {
        let (safe, trunc) = sanitize_mcp_text(p, 1024);
        ("partial", safe, Vec::new(), trunc)
    } else if let Some(obj) = card.data.args.as_object() {
        let (mut pairs, mut trunc) = (Vec::new(), false);
        for (k, v) in obj.iter().filter(|(k, _)| !is_sensitive_key(k)) {
            if pairs.len() >= 16 {
                trunc = true;
                break;
            }
            let safe_v = sanitize_mcp_value(v);
            let raw = match &safe_v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let (val, vt) = sanitize_mcp_text(&raw, 160);
            trunc |= vt;
            pairs.push(json!({ "key": display(k, 80), "value": val }));
        }
        (err_or("args"), String::new(), pairs, trunc)
    } else {
        (err_or("args"), String::new(), Vec::new(), false)
    };

    json!({
        "call_id": card.call_id,
        "server_id": server_id,
        "server": server,
        "tool": tool,
        "subject": subject,
        "hints": hints,
        "body_kind": body_kind,
        "preview": preview,
        "pairs": pairs,
        "failed": failed,
        "truncated": truncated,
    })
}

fn capture_mcp_contributions(
    state: &RuneShellState,
    ws: &HeadlessWorkspace,
    selected: &SelectedRun<'_>,
) -> Option<Value> {
    if ph::plugin_scope_denied(state, ws, MCP_PLUGIN) {
        return None;
    }
    let catalog = &ws.synced.catalog;
    let run = selected.run();
    let active_project = run
        .map(|r| r.project.as_str().to_owned())
        .or_else(|| ws.active_project_id().map(|id| id.0.clone()));
    let listed = active_project.as_deref().and_then(|pid| {
        catalog.listed_projects().find(|r| r.id.as_str() == pid)
    });

    let project = listed.map(|row| row.id.as_str().to_owned());
    let project_raw = listed.and_then(|row| row.plugins.get(MCP_PLUGIN));
    let effective_raw =
        project_raw.or_else(|| catalog.plugin_data.get(MCP_PLUGIN));

    let sidebar = project.as_ref().map(|pid| {
        json!({ "project": pid, "label": "MCP servers", "target_page": MCP_SERVERS_PAGE })
    });
    let status = effective_raw.and_then(|v| project_mcp_status(v.json()));
    let inbox = match (project.as_deref(), project_raw) {
        (Some(pid), Some(raw)) => project_mcp_inbox(pid, raw.json()),
        _ => Vec::new(),
    };

    let (mut live_server_ids, mut listed_tools) =
        (BTreeMap::new(), BTreeMap::new());
    if let Some(raw) = effective_raw {
        for row in json_arr(raw.json(), "servers") {
            let Some(name) =
                json_str(row, "name").filter(|n| valid_server_name(n))
            else {
                continue;
            };
            live_server_ids
                .insert(name.to_owned(), format!("configured/{name}"));
            for t in json_arr(row, "tools") {
                if let Some(full) = json_str(t, "name") {
                    listed_tools.insert(
                        full.to_owned(),
                        ListedToolMeta {
                            server: name.to_owned(),
                            tool: json_str(t, "tool")
                                .unwrap_or_default()
                                .to_owned(),
                            annotations: t
                                .get("annotations")
                                .cloned()
                                .unwrap_or(Value::Null),
                        },
                    );
                }
            }
        }
    }

    let mut cards = Vec::new();
    if let Some(run) = run {
        let mut seen = BTreeSet::new();
        for item in &run.items {
            if cards.len() >= 64 {
                break;
            }
            if let Item::Tool(card) = item
                && card.tool.starts_with("mcp__")
                && seen.insert(card.call_id.clone())
            {
                cards.push(project_mcp_tool_card(
                    card,
                    &live_server_ids,
                    &listed_tools,
                ));
            }
        }
    }

    Some(json!({
        "revision": digest((&project, &sidebar, &status, &inbox, &cards)),
        "project": project,
        "sidebar": sidebar,
        "status": status,
        "inbox": inbox,
        "cards": cards,
    }))
}

// ---------------------------------------------------------------------------
// 10 & 11. direnv_settings & direnv_contributions
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DirenvActiveReview {
    pub(crate) project_id: String,
    pub(crate) repo: String,
    pub(crate) content_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DirenvDecidedRecord {
    pub(crate) content_digest: String,
    pub(crate) load: bool,
}

pub(crate) fn direnv_decided_key(project_id: &str, repo: &str) -> String {
    format!("decided:{project_id}\u{1f}{repo}")
}

pub(crate) fn read_direnv_run_record(run: &RunView) -> Option<DirenvRecord> {
    let raw = run.plugin_states.get(DIRENV_PLUGIN)?;
    serde_json::from_value::<DirenvRunState>(raw.json().clone())
        .ok()?
        .now
}

pub(crate) fn read_direnv_project_data(
    ws: &HeadlessWorkspace,
    project_id: &str,
) -> Option<DirenvProjectData> {
    let raw = ws
        .synced
        .catalog
        .projects
        .iter()
        .find(|p| !p.hidden && p.id.as_str() == project_id)
        .and_then(|p| p.plugins.get(DIRENV_PLUGIN))?;
    serde_json::from_value(raw.json().clone()).ok()
}

pub(crate) fn is_direnv_decided(
    state: &RuneShellState,
    project_id: &str,
    repo: &str,
    content_digest: &str,
) -> bool {
    ph::local_ui_get::<DirenvDecidedRecord>(
        state,
        DIRENV_UI_NAMESPACE,
        &direnv_decided_key(project_id, repo),
    )
    .is_some_and(|r| r.content_digest == content_digest)
}

pub(crate) fn direnv_live_asked_matches(
    ws: &HeadlessWorkspace,
    project_id: &str,
    repo: &str,
    content_digest: &str,
) -> bool {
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
}

fn direnv_live_asked_by_repo(
    ws: &HeadlessWorkspace,
    scope_project: Option<&str>,
    trim_repo: bool,
) -> BTreeMap<(String, String), (String, String)> {
    let mut best: BTreeMap<(String, String), (String, String)> =
        BTreeMap::new();
    for run in &ws.synced.runs {
        let project_id = run.project.0.as_str();
        if !run.status.is_live()
            || scope_project.is_some_and(|s| s != project_id)
        {
            continue;
        }
        let Some(DirenvRecord::Asked { repo, envrc }) =
            read_direnv_run_record(run)
        else {
            continue;
        };
        if (trim_repo && repo.trim().is_empty()) || repo.is_empty() {
            continue;
        }
        let key = (project_id.to_owned(), repo);
        let run_id = run.id.0.as_ref();
        match best.get_mut(&key) {
            Some((cur_run, cur_envrc)) if run_id < cur_run.as_str() => {
                *cur_run = run_id.to_owned();
                *cur_envrc = envrc;
            }
            Some(_) => {}
            None => {
                best.insert(key, (run_id.to_owned(), envrc));
            }
        }
    }
    best
}

pub(crate) struct DirenvSettingRow {
    pub(crate) project_id: String,
    pub(crate) repo_id: String,
    pub(crate) label: String,
    pub(crate) enabled: bool,
    pub(crate) content_digest: String,
}

pub(crate) fn direnv_settings_rows(
    ws: &HeadlessWorkspace,
    scope_project: Option<&str>,
    limit: Option<usize>,
) -> (
    bool,
    Vec<DirenvSettingRow>,
    BTreeMap<(String, String), String>,
) {
    let stored: DirenvStoredSettings =
        ph::catalog_settings_or_default(ws, DIRENV_PLUGIN, scope_project);
    let asked_digests: BTreeMap<(String, String), String> =
        direnv_live_asked_by_repo(ws, scope_project, false)
            .into_iter()
            .map(|((pid, repo), (_, envrc))| {
                let d = digest(("envrc-asked", pid.as_str(), &repo, envrc));
                ((pid, repo), d)
            })
            .collect();

    let (mut available, mut seen, mut rows) =
        (true, BTreeSet::new(), Vec::new());
    for project in &ws.synced.catalog.projects {
        let pid = project.id.0.as_str();
        if scope_project.is_some_and(|s| s != pid) {
            continue;
        }
        let Some(plugin_value) = project.plugins.get(DIRENV_PLUGIN) else {
            continue;
        };
        let Ok(data) = serde_json::from_value::<DirenvProjectData>(
            plugin_value.json().clone(),
        ) else {
            available = false;
            continue;
        };
        available &= data.direnv;
        for repo_id in &data.envrc {
            if repo_id.is_empty()
                || limit.is_some_and(|max| rows.len() >= max)
                || !seen.insert((pid.to_owned(), repo_id.clone()))
            {
                continue;
            }
            let label = data
                .labels
                .get(repo_id)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    ws.synced
                        .catalog
                        .repos
                        .iter()
                        .find(|r| {
                            r.project.0 == pid
                                && r.id.0 == *repo_id
                                && !r.name.trim().is_empty()
                        })
                        .map(|r| r.name.trim())
                })
                .map_or_else(|| display(repo_id, 120), |s| display(s, 120));
            let content_digest = data
                .digests
                .get(repo_id)
                .filter(|d| !d.is_empty())
                .cloned()
                .or_else(|| {
                    asked_digests
                        .get(&(pid.to_owned(), repo_id.clone()))
                        .cloned()
                })
                .unwrap_or_else(|| digest(("envrc-repo", pid, repo_id)));
            rows.push(DirenvSettingRow {
                project_id: pid.to_owned(),
                repo_id: repo_id.clone(),
                label,
                enabled: stored.repos.get(repo_id).copied() == Some(true),
                content_digest,
            });
        }
    }
    (available, rows, asked_digests)
}

fn capture_direnv_settings(ws: &HeadlessWorkspace) -> Option<Value> {
    let params = plugin_route_params(ws, DIRENV_PLUGIN, DIRENV_SETTINGS_PAGE)?;
    let scope_project = non_empty_param(params, PROJECT_PARAM);
    let (available, rows_meta, asked_digests) =
        direnv_settings_rows(ws, scope_project.as_deref(), Some(64));

    let has_review_slot = rows_meta.iter().any(|r| {
        asked_digests.contains_key(&(r.project_id.clone(), r.repo_id.clone()))
    });
    let rows: Vec<Value> = rows_meta
        .into_iter()
        .map(|r| {
            let rev = digest((
                &r.project_id,
                &r.repo_id,
                r.enabled,
                &r.content_digest,
                available,
            ));
            json!({
                "project_id": r.project_id,
                "repo_id": r.repo_id,
                "label": r.label,
                "enabled": r.enabled,
                "content_digest": r.content_digest,
                "revision": rev,
            })
        })
        .collect();

    Some(json!({
        "revision": digest((&scope_project, available, &rows, has_review_slot)),
        "scope_project": scope_project,
        "direnv_available": available,
        "rows": rows,
        "has_review_slot": has_review_slot,
    }))
}

fn direnv_pending_item_json(
    project_id: &str,
    repo: &str,
    run_id: &str,
    content_digest: &str,
) -> Value {
    let inbox_item_id = format!("envrc:{repo}");
    let revision =
        digest((project_id, repo, run_id, content_digest, &inbox_item_id));
    json!({
        "project_id": project_id,
        "repo": repo,
        "run_id": run_id,
        "content_digest": content_digest,
        "revision": revision,
        "inbox_item_id": inbox_item_id,
    })
}

fn capture_direnv_contributions(
    state: &RuneShellState,
    ws: &HeadlessWorkspace,
) -> Option<Value> {
    let active_review: Option<DirenvActiveReview> =
        ph::local_ui_get(state, DIRENV_UI_NAMESPACE, DIRENV_ACTIVE_REVIEW_KEY);
    let active_project = ws.active_project_id().map(|id| id.0.clone());

    let mut banner = json!({ "kind": "none" });
    let mut composer_pending = None;
    let mut composer_target = None;

    if let Route::Run(run_id) = ws.route()
        && let Some(run) = ws.synced.runs.iter().find(|r| r.id == *run_id)
        && let Some(record) = read_direnv_run_record(run)
    {
        let (live, run_str, run_project) = (
            run.status.is_live(),
            run.id.0.to_string(),
            run.project.0.clone(),
        );
        match record {
            DirenvRecord::Loading { since } if live => {
                banner = json!({
                    "kind": "loading",
                    "run_id": run_str,
                    "since_ms": i64::try_from(since).unwrap_or(i64::MAX),
                });
            }
            DirenvRecord::Failed { status, output } => {
                banner = json!({
                    "kind": "failed",
                    "run_id": run_str,
                    "exit_code": display(&status, 64),
                    "output_preview": display(&output, 400),
                });
            }
            DirenvRecord::Asked { repo, envrc }
                if live
                    && !repo.trim().is_empty()
                    && active_project
                        .as_deref()
                        .is_none_or(|p| p == run_project) =>
            {
                let d = envrc_content_digest(&run_project, &repo, &envrc);
                if !is_direnv_decided(state, &run_project, &repo, &d) {
                    composer_pending = Some(direnv_pending_item_json(
                        &run_project,
                        &repo,
                        &run_str,
                        &d,
                    ));
                    composer_target = Some((run_project, repo, d));
                }
            }
            _ => {}
        }
    }

    let (mut inbox_pending, mut inbox_targets) = (Vec::new(), Vec::new());
    if let Some(pid) = active_project.as_deref() {
        for ((_, repo), (run_id, envrc)) in
            direnv_live_asked_by_repo(ws, Some(pid), true)
        {
            if inbox_pending.len() >= 32 {
                break;
            }
            let d = envrc_content_digest(pid, &repo, &envrc);
            if !is_direnv_decided(state, pid, &repo, &d) {
                inbox_pending
                    .push(direnv_pending_item_json(pid, &repo, &run_id, &d));
                inbox_targets.push((pid.to_owned(), repo, d));
            }
        }
    }

    let settings: DirenvStoredSettings =
        ph::catalog_settings_or_default(ws, DIRENV_PLUGIN, None);
    let (mut menu_project, mut direnv_installed, mut menu_repos) =
        (None, false, Vec::new());
    if let Some(pid) = active_project.as_deref()
        && let Some(data) = read_direnv_project_data(ws, pid)
    {
        direnv_installed = data.direnv;
        if !data.envrc.is_empty() {
            menu_project = Some(pid.to_owned());
            for repo in data.envrc.into_iter().take(32) {
                let enabled = settings.repos.get(&repo) == Some(&true);
                menu_repos.push(json!({
                    "project_id": pid,
                    "repo": repo,
                    "enabled": enabled,
                    "revision": digest((pid, &repo, enabled, direnv_installed)),
                }));
            }
        }
    }

    let has_review_slot = composer_target.is_some()
        || active_review.as_ref().is_some_and(|a| {
            active_project.as_deref().is_none_or(|p| p == a.project_id)
                && inbox_targets.iter().any(|(p, r, d)| {
                    p == &a.project_id && r == &a.repo && d == &a.content_digest
                })
        });

    if banner["kind"] == "none"
        && composer_pending.is_none()
        && inbox_pending.is_empty()
        && menu_project.is_none()
    {
        return None;
    }

    Some(json!({
        "revision": digest((
            &banner,
            &composer_pending,
            &inbox_pending,
            &menu_project,
            direnv_installed,
            &menu_repos,
            has_review_slot,
        )),
        "banner": banner,
        "composer_pending": composer_pending,
        "inbox_pending": inbox_pending,
        "menu_project": menu_project,
        "direnv_installed": direnv_installed,
        "menu_repos": menu_repos,
        "has_review_slot": has_review_slot,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_sanitization_strips_env_headers_tokens_and_url_credentials() {
        let secret = "mcp-ui-env-secret-canary-77301";
        let header = "tok-ui-header-canary-66209";

        let http = sanitize_mcp_transport(&format!(
            "https://alice:{secret}@mcp.example.invalid/sse?api_key={secret}#frag"
        ));
        assert_eq!(http, "https://mcp.example.invalid/sse");
        assert!(!http.contains(secret));

        let stdio = sanitize_mcp_transport(&format!(
            "npx -y @example/docs --token={secret}"
        ));
        assert_eq!(stdio, "npx -y @example/docs --token=[redacted]");
        assert!(!stdio.contains(secret));

        let (late_text, _) =
            sanitize_mcp_text(&format!("late response token={secret}"), 1024);
        assert_eq!(late_text, "late response token=[redacted]");
        assert!(!late_text.contains(secret));

        let (auth_err, _) = sanitize_mcp_text(
            &format!("permission denied Authorization: Bearer {header}"),
            1024,
        );
        assert!(!auth_err.contains(header));

        let sanitized = sanitize_mcp_value(&json!({
            "command": "npx",
            "args": ["-y", "@example/docs", format!("--token={secret}")],
            "env": { "API_KEY": secret },
            "headers": { "Authorization": format!("Bearer {header}") },
        }));
        let serialized = serde_json::to_string(&sanitized).unwrap();
        assert!(!serialized.contains(secret));
        assert!(!serialized.contains(header));
    }
}
