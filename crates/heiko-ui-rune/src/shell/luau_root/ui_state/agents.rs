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
            AgentData,
            OverviewData,
            PLUGIN as AGENTS_PLUGIN,
            ScheduledData,
            StatusData,
            StoredSettings as AgentStoredSettings,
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
    client_workspace::SelectedRun,
    plugins::registry,
    route::{PROJECT_PARAM, Route},
    view::{Item, RunView, ToolCard as StateToolCard},
    workspace::headless::HeadlessWorkspace,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    RuneShellState,
    plugins::{self, plugin_input_key},
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as display,
        plugin_helpers::{
            agent_status_label,
            agent_trigger_kind_label,
            agent_trigger_label,
            agent_used_share,
            catalog_plugin_data_raw,
            catalog_settings_in,
            catalog_settings_or_default,
            find_agent_project,
            local_ui_get,
            local_ui_get_or_default,
            local_ui_get_raw,
            plugin_input_text,
            plugin_scope_denied,
            project_agent_name,
            read_overview,
        },
    },
};

// ---------------------------------------------------------------------------
// Shared constants & small helpers (no heiko-ui-client dependency)
// ---------------------------------------------------------------------------

const AGENTS_OVERVIEW_PAGE: &str = "agents";
const AGENTS_SETTINGS_PAGE: &str = "settings";
const SECTION_PARAM: &str = "section";
const WAKES_SECTION: &str = "wakes";
const ALLOWANCE_BARS: u32 = 12;
const MAX_AGENTS: usize = 64;
const MAX_NOTICES: usize = 32;
const MAX_CHOICES: usize = 8;
const MAX_EVENT_CARDS: usize = 8;
const MAX_EVENTS_PER_CARD: usize = 16;
const MAX_VERSIONS: usize = 16;
const MAX_DATA_PREVIEW_BYTES: usize = 200;
const MAX_DIAGNOSTIC_BYTES: usize = 240;
const MAX_TRIGGERS: usize = 32;
const MAX_SCHEDULED: usize = 32;
const DEFAULT_PREVIEW_LIMIT: usize = 4;
const PANEL_ROOM: usize = 22;
const PAGE_ROOM: usize = 96;

pub(crate) const NOTICE_UI_NAMESPACE: &str = "heiko-agents-notices";
const NOTICE_STATE_PREFIX: &str = "notice_state:";

pub(crate) const WAKES_UI_NAMESPACE: &str = "heiko-agents-wakes";
const CONFIRM_PREFIX: &str = "confirm:";
const PENDING_ITEM_PREFIX: &str = "pending_item:";

pub(crate) const PLUGIN_DETAILS_UI_NAMESPACE: &str = "heiko-luau-plugins-ui";
pub(crate) const PLUGIN_DETAILS_EXPANDED_KEY: &str = "expanded_tests";
const LUAU_PLUGINS_MANAGER: &str = "heiko-luau-plugins";
const LUAU_PLUGINS_PAGE: &str = "luau-plugins";
const REPO_LABEL: &str = "heiko-plugins";
const PACKAGE_ID_PARAM: &str = "package_id";
const MAX_PACKAGES: usize = 64;
const MAX_TESTS: usize = 128;
const MAX_ITEMS: usize = 32;

pub(crate) const MCP_PLUGIN: &str = "heiko-mcp";
const MCP_SERVERS_PAGE: &str = "servers";
const MCP_EDITOR_STATE_PREFIX: &str = "client-mcp-editor.";
const MCP_NAME_INPUT_PREFIX: &str = "client-mcp-name.";
const MCP_ENTRY_INPUT_PREFIX: &str = "client-mcp-entry.";
const MCP_ENTRY_SLOT: &str = "native/mcp-editor-entry";
const MCP_PENDING_REMOVAL_KEY: &str = "client-mcp-actions-removing";
const MAX_EDITABLE_SERVERS: usize = 64;
const MAX_MCP_SERVERS: usize = 128;
const MAX_MCP_PENDING: usize = 32;
const MAX_MCP_CARDS: usize = 64;
const MAX_MCP_PAIRS: usize = 16;
const MAX_MCP_PREVIEW_BYTES: usize = 1024;
const MAX_MCP_PAIR_VALUE_BYTES: usize = 160;
const MAX_MCP_ENTRY_PREVIEW_BYTES: usize = 240;
const MAX_SERVER_NAME_BYTES: usize = 64;
const NEEDS_AUTH: &str = "needs-auth";

pub(crate) const DIRENV_PLUGIN: &str = "heiko-direnv";
const DIRENV_SETTINGS_PAGE: &str = "settings";
pub(crate) const DIRENV_UI_NAMESPACE: &str = "heiko-direnv-contributions";
const DIRENV_ACTIVE_REVIEW_KEY: &str = "active_review";
const DIRENV_DECIDED_PREFIX: &str = "decided:";
const MAX_DIRENV_REPOS: usize = 64;
const MAX_INBOX_PENDING: usize = 32;
const MAX_MENU_REPOS: usize = 32;
const MAX_OUTPUT_PREVIEW_BYTES: usize = 400;

const DEFAULT_EFFORT: &str = "low";
const EFFORTS: [&str; 3] = ["low", "medium", "high"];
const CAPS: [u64; 5] = [250_000, 500_000, 1_000_000, 2_000_000, 5_000_000];
const WINDOWS: [(u64, &str); 4] =
    [(10, "10 s"), (30, "30 s"), (60, "1 min"), (300, "5 min")];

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
    let (
        agents_overview,
        notices_capture,
        agent_panel,
        agent_wakes,
        agent_settings,
        mcp_editor,
        mcp_actions,
        mcp_contributions,
        direnv_settings,
        direnv_contributions,
    ) = state.with_workspace(|workspace| {
        let selected = workspace.selected_client_run();
        (
            capture_agents_overview(workspace),
            capture_agents_notices_workspace(state, workspace),
            capture_agent_panel(workspace),
            capture_agent_wakes(state, workspace),
            capture_agent_settings(workspace),
            capture_mcp_editor(state, workspace),
            capture_mcp_actions(state, workspace),
            capture_mcp_contributions(state, workspace, &selected),
            capture_direnv_settings(workspace),
            capture_direnv_contributions(state, workspace),
        )
    });

    let agents_notices =
        notices_capture.map(|(surface, agent_filter, overview, notices)| {
            let waiting_count = provider_waiting_count(
                state,
                &overview,
                agent_filter.as_deref(),
            );
            let revision = digest((surface, waiting_count, &notices));
            json!({
                "revision": revision,
                "surface": surface,
                "waiting_count": waiting_count,
                "notices": notices,
            })
        });
    let plugin_details = capture_plugin_details(state);

    for (key, value) in [
        ("agents_overview", agents_overview),
        ("agents_notices", agents_notices),
        ("agent_panel", agent_panel),
        ("agent_wakes", agent_wakes),
        ("agent_settings", agent_settings),
        ("plugin_details", plugin_details),
        ("mcp_editor", mcp_editor),
        ("mcp_actions", mcp_actions),
        ("mcp_contributions", mcp_contributions),
        ("direnv_settings", direnv_settings),
        ("direnv_contributions", direnv_contributions),
    ] {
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

pub(crate) fn valid_server_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_SERVER_NAME_BYTES
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
        })
}

pub(crate) fn is_valid_entry_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Pure-Rust SHA-256 hex digest matching `heiko-mcp`'s `entry_hash(entry)`.
pub(crate) fn mcp_entry_hash(entry: &Value) -> String {
    sha256_hex(entry.to_string().as_bytes())
}

fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1,
        0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
        0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
        0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
        0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c,
        0x1f83d9ab, 0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7)
                ^ w[i - 15].rotate_right(18)
                ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17)
                ^ w[i - 2].rotate_right(19)
                ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 =
                e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 =
                a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }

    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write as _;
        let _ = write!(out, "{word:08x}");
    }
    out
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

fn events_label(count: usize) -> String {
    match count {
        0 => "no events".to_owned(),
        n => heiko_ui_data::format::counted(n, "event"),
    }
}

fn waits_on_you_overview(agent: &AgentData) -> usize {
    let state_wait =
        matches!(agent.status, StatusData::AtCap | StatusData::Broken { .. });
    agent.notices.len() + usize::from(state_wait)
}

fn waits_on_you_panel(agent: &AgentData) -> usize {
    let state_wait =
        matches!(agent.status, StatusData::AtCap | StatusData::Broken { .. });
    let notice_count = agent
        .notices
        .iter()
        .filter(|notice| !notice.id.trim().is_empty())
        .count();
    notice_count + usize::from(state_wait)
}

fn next_wake(agent: &AgentData) -> Option<i64> {
    agent
        .triggers
        .iter()
        .filter_map(|trigger| trigger.next)
        .chain(agent.scheduled.iter().map(|scheduled| scheduled.next))
        .min()
}

pub(crate) fn live_chat_run(
    workspace: &HeadlessWorkspace,
    project_id: Option<&str>,
    chat: Option<&str>,
) -> Option<String> {
    let project_id = project_id?;
    let chat = chat.map(str::trim).filter(|id| !id.is_empty())?;
    let run_id = RunId(chat.into());
    if workspace.synced.closed.contains(&run_id) {
        return None;
    }
    if workspace
        .synced
        .runs
        .iter()
        .find(|run| run.id == run_id)
        .is_some_and(|run| run.project.as_str() != project_id)
    {
        return None;
    }
    Some(chat.to_owned())
}

// ---------------------------------------------------------------------------
// 1. agents_overview
// ---------------------------------------------------------------------------

fn is_overview_route(route: &Route) -> bool {
    matches!(
        route,
        Route::Plugin { plugin, page, params }
            if plugin == AGENTS_PLUGIN
                && page == AGENTS_OVERVIEW_PAGE
                && !params.contains_key(SECTION_PARAM)
    )
}

fn capture_agents_overview(workspace: &HeadlessWorkspace) -> Option<Value> {
    if !is_overview_route(workspace.route()) {
        return None;
    }
    let overview = read_overview(workspace).unwrap_or_default();
    let mut rows = Vec::with_capacity(overview.agents.len().min(MAX_AGENTS));
    let mut seen_ids = BTreeSet::new();
    let mut waits = 0usize;

    for agent in overview.agents.iter().take(MAX_AGENTS) {
        if agent.name.trim().is_empty() {
            continue;
        }
        let project_id = find_agent_project(workspace, &agent.name);
        let chat_run_id = live_chat_run(
            workspace,
            project_id.as_deref(),
            agent.chat.as_deref(),
        );
        let has_chat = project_id.is_some() && chat_run_id.is_some();
        let status = status_str(&agent.status);
        let can_allow_more = status == "at_cap";
        waits = waits.saturating_add(waits_on_you_overview(agent));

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

        let caption = match (&agent.status, next_wake(agent)) {
            (StatusData::Working, _) => Some(events_label(agent.queued)),
            (StatusData::Paused | StatusData::AtCap, _) => {
                Some(format!("{} waiting", events_label(agent.queued)))
            }
            (StatusData::Waiting, Some(_)) => Some("scheduled".to_owned()),
            (StatusData::Waiting, None) | (StatusData::Broken { .. }, _) => {
                None
            }
        };

        let wakes: Vec<Value> = agent
            .triggers
            .iter()
            .take(8)
            .map(|trigger| {
                json!({
                    "kind": agent_trigger_kind_label(&trigger.kind),
                    "label": display(&agent_trigger_label(&trigger.kind), 120),
                    "error": trigger.error.is_some(),
                })
            })
            .collect();

        let share = agent_used_share(agent.used_today, agent.cap_today);
        let lit = (share * ALLOWANCE_BARS as f32).round() as u32;
        let allowance_lit = if share > 0.0 { lit.max(1) } else { 0 };

        let (last_line, last_at_ms) = match &agent.last {
            Some(last) => (
                Some(display(&last.line, 160)),
                Some(last.at.saturating_mul(1000)),
            ),
            None => (None, None),
        };

        rows.push(json!({
            "id": id,
            "revision": revision,
            "name": display(&agent.name, 80),
            "purpose": display(&agent.purpose, 240),
            "status": status,
            "status_label": agent_status_label(&agent.status),
            "caption": caption,
            "sandbox_warning": agent.sandbox.as_deref().map(|w| display(w, 200)),
            "wakes": wakes,
            "last_line": last_line,
            "last_at_ms": last_at_ms,
            "allowance_percent": format!("{:.0}%", share * 100.0),
            "allowance_lit": allowance_lit,
            "allowance_total": ALLOWANCE_BARS,
            "allowance_hot": can_allow_more,
            "project_id": project_id,
            "chat_run_id": chat_run_id,
            "has_chat": has_chat,
            "can_allow_more": can_allow_more,
        }));
    }

    let total = rows.len();
    let revision = digest((total, waits, &rows));
    Some(json!({
        "revision": revision,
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
struct NoticeLocalState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_request: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn notice_state_key(agent: &str, notice_id: &str) -> String {
    format!("{NOTICE_STATE_PREFIX}{agent}\u{1f}{notice_id}")
}

fn read_notice_draft(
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
    if let Some(val) = local_ui_get_raw(state, AGENTS_PLUGIN, &dkey) {
        return val.as_str().unwrap_or_default().to_owned();
    }
    workspace
        .synced
        .ui_state
        .of(AGENTS_PLUGIN)
        .get(&dkey)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

pub(crate) fn notice_surface_and_filter(
    workspace: &HeadlessWorkspace,
    overview: &OverviewData,
) -> Option<(&'static str, Option<String>)> {
    match workspace.route() {
        Route::Plugin {
            plugin,
            page,
            params,
        } if plugin == AGENTS_PLUGIN
            && page == AGENTS_OVERVIEW_PAGE
            && !params.contains_key(SECTION_PARAM) =>
        {
            Some(("overview", None))
        }
        Route::Inbox { done: false, .. } => {
            let filter = workspace.active_project_id().and_then(|project| {
                project_agent_name(workspace, project.as_str())
            });
            Some(("inbox", filter))
        }
        Route::Run(run_id) => {
            let run_str = run_id.0.as_ref();
            let by_chat = overview
                .agents
                .iter()
                .find(|agent| agent.chat.as_deref() == Some(run_str))
                .map(|agent| agent.name.clone());
            if let Some(agent_name) = by_chat {
                return Some(("inspector", Some(agent_name)));
            }
            let project_agent = workspace
                .synced
                .runs
                .iter()
                .find(|run| run.id == *run_id)
                .and_then(|run| {
                    project_agent_name(workspace, run.project.as_str())
                });
            project_agent.map(|name| ("inspector", Some(name)))
        }
        _ => None,
    }
}

fn provider_waiting_count(
    state: &RuneShellState,
    overview: &OverviewData,
    agent_filter: Option<&str>,
) -> usize {
    let from_waiting_point: Option<usize> =
        plugins::contributions_by(state, points::WAITING, &AtApp)
            .into_iter()
            .find(|(owner, _)| *owner == AGENTS_PLUGIN)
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

fn capture_agents_notices_workspace(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<(&'static str, Option<String>, OverviewData, Vec<Value>)> {
    let overview = read_overview(workspace)?;
    let (surface, agent_filter) =
        notice_surface_and_filter(workspace, &overview)?;
    let mut seen = BTreeSet::new();
    let mut notices = Vec::new();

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
            if notices.len() >= MAX_NOTICES {
                break;
            }
            if notice.id.trim().is_empty()
                || !seen.insert((agent.name.clone(), notice.id.clone()))
            {
                continue;
            }
            let (kind, choices) = match &notice.choices {
                None => ("note", Vec::new()),
                Some(choices) if !choices.is_empty() => (
                    "choices",
                    choices.iter().take(MAX_CHOICES).cloned().collect(),
                ),
                Some(_) => ("free_text", Vec::new()),
            };
            let local: NoticeLocalState = local_ui_get_or_default(
                state,
                NOTICE_UI_NAMESPACE,
                &notice_state_key(&agent.name, &notice.id),
            );
            let pending = local.pending_request.is_some();
            let draft = if kind == "free_text" {
                read_notice_draft(state, workspace, &agent.name, &notice.id)
            } else {
                String::new()
            };
            let input_key = answer_input_id(&agent.name, &notice.id);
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
                "input_key": input_key,
            }));
        }
    }

    Some((surface, agent_filter, overview, notices))
}

// ---------------------------------------------------------------------------
// 3. agent_panel
// ---------------------------------------------------------------------------

fn sanitize_panel_diagnostic(raw: &str) -> Option<String> {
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

fn parse_event_card(text: &str) -> Option<Value> {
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
            events.push(json!({
                "kind": kind,
                "trigger": display(trigger, 80),
                "id": display(id, 120),
                "data_preview": data_preview,
                "time": display(time, 32),
            }));
        }
    }
    (parsed == count).then(|| {
        json!({
            "count": count,
            "span": display(span, 64),
            "events": events,
        })
    })
}

fn project_versions(versions: &[VersionData]) -> Vec<Value> {
    versions
        .iter()
        .take(MAX_VERSIONS)
        .map(|version| {
            let state = if version.live {
                "live"
            } else if version.error.is_some() {
                "failed"
            } else {
                "earlier"
            };
            let passed_tests =
                version.tests.iter().filter(|test| test.passed).count();
            let total_tests = version.tests.len();
            let commit_short: String = version.commit.chars().take(8).collect();
            json!({
                "commit_short": commit_short,
                "summary": display(&version.summary, 160),
                "state": state,
                "passed_tests": passed_tests,
                "total_tests": total_tests,
            })
        })
        .collect()
}

fn project_latest_events(items: &[Item]) -> Vec<Value> {
    let mut cards: Vec<Value> = items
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

fn capture_agent_panel(workspace: &HeadlessWorkspace) -> Option<Value> {
    let Route::Run(run_id) = workspace.route() else {
        return None;
    };
    if workspace.synced.closed.contains(run_id) {
        return None;
    }
    let live_run =
        workspace.synced.runs.iter().find(|run| run.id == *run_id)?;
    let agent_name = project_agent_name(workspace, live_run.project.as_str())?;
    let overview = read_overview(workspace)?;
    let run_str = run_id.0.as_ref();
    let agent = overview.agents.iter().find(|entry| {
        entry.name == agent_name && entry.chat.as_deref() == Some(run_str)
    })?;

    let status = status_str(&agent.status);
    let paused = status == "paused";
    let at_cap = status == "at_cap";
    let share = agent_used_share(agent.used_today, agent.cap_today);
    let lit = (share * ALLOWANCE_BARS as f32).round() as u32;
    let allowance_lit = if share > 0.0 { lit.max(1) } else { 0 };
    let allowance_percent = format!("{:.0}%", share * 100.0);
    let waits = waits_on_you_panel(agent);
    let versions = project_versions(&agent.versions);
    let latest_events = project_latest_events(&live_run.items);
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
        "status_label": agent_status_label(&agent.status),
        "model": model,
        "effort": effort,
        "queued": agent.queued,
        "waits": waits,
        "allowance_percent": allowance_percent,
        "allowance_lit": allowance_lit,
        "allowance_total": ALLOWANCE_BARS,
        "can_pause": !paused,
        "can_resume": paused,
        "can_allow_more": at_cap,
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
struct WakeConfirmState {
    agent: String,
    name: String,
    revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct WakePendingItemState {
    pending_request: String,
}

pub(crate) fn wakes_active_placement(
    workspace: &HeadlessWorkspace,
    overview: &OverviewData,
) -> Option<(&'static str, String, String)> {
    match workspace.route() {
        Route::Plugin {
            plugin,
            page,
            params,
        } if plugin == AGENTS_PLUGIN
            && page == AGENTS_OVERVIEW_PAGE
            && params.get(SECTION_PARAM).map(String::as_str)
                == Some(WAKES_SECTION) =>
        {
            let project_id = params.get("project")?.as_str();
            let agent_name = project_agent_name(workspace, project_id)?;
            overview
                .agents
                .iter()
                .any(|agent| agent.name == agent_name)
                .then(|| ("full_page", agent_name, project_id.to_owned()))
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
                    "inspector_preview",
                    agent.name.clone(),
                    project_id,
                ));
            }
            let run =
                workspace.synced.runs.iter().find(|run| run.id == *run_id)?;
            let project_id = run.project.as_str();
            let agent_name = project_agent_name(workspace, project_id)?;
            overview
                .agents
                .iter()
                .any(|agent| agent.name == agent_name)
                .then(|| {
                    ("inspector_preview", agent_name, project_id.to_owned())
                })
        }
        _ => None,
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

pub(crate) fn scheduled_note(scheduled: &ScheduledData) -> Option<String> {
    let repeating_when = scheduled
        .when
        .as_ref()
        .filter(|when| !matches!(when, WhenData::Once { .. }));
    let text = match (repeating_when, scheduled.note.trim().is_empty()) {
        (Some(when), true) => when_label(when),
        (Some(when), false) => {
            format!("{} · {}", when_label(when), scheduled.note)
        }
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
        .is_some_and(|when| !matches!(when, WhenData::Once { .. }));
    let next_ms = item.next.saturating_mul(1000);
    let note = scheduled_note(item).map(|text| display(&text, 240));
    let row_revision =
        digest((agent_name, &item.name, repeats, next_ms, &note, pending));
    (repeats, next_ms, note, row_revision)
}

fn capture_agent_wakes(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<Value> {
    let overview = read_overview(workspace)?;
    let (placement, agent_name, project_id) =
        wakes_active_placement(workspace, &overview)?;
    let agent = overview
        .agents
        .iter()
        .find(|entry| entry.name == agent_name)?;

    let total_count =
        agent.triggers.len().saturating_add(agent.scheduled.len());
    let (room, preview_limit) = if placement == "inspector_preview" {
        (PANEL_ROOM, DEFAULT_PREVIEW_LIMIT)
    } else {
        (PAGE_ROOM, MAX_TRIGGERS + MAX_SCHEDULED)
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
        triggers.push(json!({
            "name": display(&trigger.name, 80),
            "kind_label": agent_trigger_kind_label(&trigger.kind),
            "label": clipped(&agent_trigger_label(&trigger.kind), room),
            "connection": trigger_connection(trigger),
            "live": trigger.live,
            "next_ms": trigger.next.map(|sec| sec.saturating_mul(1000)),
            "last_ms": trigger.last.map(|sec| sec.saturating_mul(1000)),
            "error": trigger.error.as_deref().map(|err| display(err, 200)),
        }));
    }

    let mut scheduled = Vec::new();
    let mut scheduled_meta: Vec<(String, String, String, bool)> = Vec::new();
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
        let pending = local_ui_get::<WakePendingItemState>(
            state,
            WAKES_UI_NAMESPACE,
            &format!("{PENDING_ITEM_PREFIX}{}\u{1f}{}", agent.name, item.name),
        )
        .is_some();
        let (repeats, next_ms, note, row_revision) =
            scheduled_row_revision(&agent.name, item, pending);
        scheduled_meta.push((
            agent.name.clone(),
            item.name.clone(),
            row_revision.clone(),
            pending,
        ));
        scheduled.push(json!({
            "agent": agent.name,
            "name": item.name,
            "revision": row_revision,
            "repeats": repeats,
            "next_ms": next_ms,
            "note": note,
            "pending": pending,
        }));
    }

    let confirming: Option<String> = local_ui_get::<WakeConfirmState>(
        state,
        WAKES_UI_NAMESPACE,
        &format!("{CONFIRM_PREFIX}{}", agent.name),
    )
    .and_then(|confirm| {
        scheduled_meta
            .iter()
            .find(|(a, n, rev, pend)| {
                a == &confirm.agent
                    && n == &confirm.name
                    && rev == &confirm.revision
                    && !*pend
            })
            .map(|(_, n, _, _)| n.clone())
    });

    let can_open_full =
        placement == "inspector_preview" && !project_id.is_empty();
    let can_go_back = placement == "full_page" && workspace.can_go_back();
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

fn fallback_default_model() -> String {
    let plan = heiko_ai::model::plan_models();
    plan.iter()
        .find(|model| {
            heiko_ai::model::family_version(&model.id)
                .is_some_and(|(family, _)| family == "luna")
        })
        .or(plan.first())
        .map_or_else(|| "gpt-6-luna".to_owned(), |model| model.id.clone())
}

fn cap_label(tokens: u64) -> String {
    if tokens >= 1_000_000 && tokens.is_multiple_of(1_000_000) {
        format!("{}M", tokens / 1_000_000)
    } else {
        heiko_ui_data::format::tokens(tokens)
    }
}

pub(crate) fn agent_settings_models(
    overview: Option<&Value>,
) -> (Vec<String>, String) {
    let mut seen = BTreeSet::new();
    let live: Vec<String> = overview
        .and_then(|data| data.get("models"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|id| !id.is_empty())
        .filter(|id| seen.insert((*id).to_owned()))
        .map(str::to_owned)
        .collect();
    let models = if !live.is_empty() {
        live
    } else {
        heiko_ai::model::plan_models()
            .into_iter()
            .map(|plan| plan.id.clone())
            .collect()
    };
    let default_model = overview
        .and_then(|data| data.get("default_model"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(fallback_default_model);
    (models, default_model)
}

fn capture_agent_settings(workspace: &HeadlessWorkspace) -> Option<Value> {
    let Route::Plugin {
        plugin,
        page,
        params,
    } = workspace.route()
    else {
        return None;
    };
    if plugin != AGENTS_PLUGIN || page != AGENTS_SETTINGS_PAGE {
        return None;
    }

    let scope_project = params
        .get(PROJECT_PARAM)
        .filter(|project| !project.is_empty())
        .cloned();

    let (stored, _raw_settings, error) =
        catalog_settings_in::<AgentStoredSettings>(
            workspace,
            AGENTS_PLUGIN,
            scope_project.as_deref(),
            "Stored agent settings could not be read; showing defaults.",
        );

    let overview = catalog_plugin_data_raw(workspace, AGENTS_PLUGIN);
    let (models, default_model) = agent_settings_models(overview);
    let picked_model = stored.model.clone().unwrap_or(default_model);
    let picked_effort = stored.effort.as_deref().unwrap_or(DEFAULT_EFFORT);

    let rows = vec![
        json!({
            "field": "model",
            "label": "Model",
            "caption": "What its turns run on.",
            "choices": models.into_iter().map(|id| {
                let active = id == picked_model;
                json!({
                    "id": id,
                    "label": display(&id, 200),
                    "value": id,
                    "active": active,
                })
            }).collect::<Vec<_>>(),
        }),
        json!({
            "field": "effort",
            "label": "Effort",
            "caption": "How hard each turn thinks.",
            "choices": EFFORTS.into_iter().map(|effort| {
                json!({
                    "id": effort,
                    "label": effort,
                    "value": effort,
                    "active": effort == picked_effort,
                })
            }).collect::<Vec<_>>(),
        }),
        json!({
            "field": "daily_cap",
            "label": "Most it may use a day",
            "caption": "At the cap it stops until tomorrow, or until you allow more.",
            "choices": CAPS.into_iter().map(|cap| {
                let value = cap.to_string();
                json!({
                    "id": value,
                    "label": cap_label(cap),
                    "value": value,
                    "active": cap == stored.daily_cap,
                })
            }).collect::<Vec<_>>(),
        }),
        json!({
            "field": "window_secs",
            "label": "Gather events for",
            "caption": "An event waits this long for others, so a burst is one turn.",
            "choices": WINDOWS.into_iter().map(|(seconds, label)| {
                let value = seconds.to_string();
                json!({
                    "id": value,
                    "label": label,
                    "value": value,
                    "active": seconds == stored.window_secs,
                })
            }).collect::<Vec<_>>(),
        }),
    ];

    let revision = digest((&scope_project, &rows, &error));
    Some(json!({
        "revision": revision,
        "scope_project": scope_project,
        "rows": rows,
        "error": error,
    }))
}

// ---------------------------------------------------------------------------
// 6. plugin_details
// ---------------------------------------------------------------------------

fn json_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn json_bool(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

pub(crate) fn plugin_entry_id(entry: &Value) -> String {
    digest((
        json_str(entry, "name").unwrap_or_default(),
        json_str(entry, "version").unwrap_or_default(),
        json_str(entry, "approval_digest").unwrap_or_default(),
    ))
}

pub(crate) fn standing_grown(standing: Option<&Value>) -> Vec<String> {
    standing
        .and_then(|s| s.get("grown"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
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
    PREFIXES.iter().any(|prefix| clean.starts_with(prefix))
        || (clean.len() >= 3
            && clean.as_bytes()[0].is_ascii_alphabetic()
            && clean.as_bytes()[1] == b':'
            && matches!(clean.as_bytes()[2], b'\\' | b'/'))
}

fn looks_like_source_line(line: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "```",
        "local ",
        "function ",
        "return heiko.plugin",
        "heiko.plugin",
        "require(",
    ];
    let trimmed = line.trim_start();
    trimmed == "end" || PREFIXES.iter().any(|p| trimmed.starts_with(p))
}

fn strip_luau_string_chunks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("[string \"") {
        out.push_str(&rest[..start]);
        let after = &rest[start + "[string \"".len()..];
        if let Some(end) = after.find("\"]") {
            out.push_str("[plugin]");
            rest = &after[end + "\"]".len()..];
        } else {
            out.push_str("[plugin]");
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

fn sanitize_plugin_diagnostic(raw: &str, limit: usize) -> String {
    let mut kept_lines = Vec::new();
    let mut in_fence = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() || looks_like_source_line(trimmed) {
            continue;
        }
        let cleaned = strip_luau_string_chunks(trimmed);
        let redacted = cleaned
            .split_whitespace()
            .map(|tok| {
                if is_private_path(tok) {
                    "[redacted-path]"
                } else {
                    tok
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        if !redacted.is_empty() {
            kept_lines.push(redacted);
        }
    }
    let joined = kept_lines.join(" ");
    if joined.is_empty() && !raw.trim().is_empty() {
        return "Diagnostic details redacted.".to_owned();
    }
    display(&joined, limit)
}

fn sanitize_test_file(raw: &str) -> String {
    let trimmed = raw.trim();
    if is_private_path(trimmed) {
        let base = trimmed
            .rsplit(['/', '\\'])
            .next()
            .filter(|part| !part.is_empty())
            .unwrap_or("[redacted-path]");
        return display(base, 128);
    }
    display(trimmed, 128)
}

fn is_own_folder(plugin: &str, folder: &str) -> bool {
    if plugin.is_empty()
        || folder
            .split(['/', '\\'])
            .any(|segment| matches!(segment, "." | ".."))
    {
        return false;
    }
    for own in [format!("data/{plugin}"), format!("repository/{plugin}")] {
        if folder == own
            || folder
                .strip_prefix(own.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        {
            return true;
        }
    }
    false
}

fn folder_words(folder: &str) -> String {
    let under = |root: &str| {
        folder
            .strip_prefix(root)
            .and_then(|rest| rest.strip_prefix('/'))
    };
    if folder == "workspace" {
        "reading the run's workspace".to_owned()
    } else if folder == "package" || under("package").is_some() {
        "reading its own package".to_owned()
    } else if folder == "skills" {
        "reading your skills folder".to_owned()
    } else if folder == "data" {
        "reading heiko's data folder".to_owned()
    } else if let Some(rest) = under("data") {
        format!("reading `{}` in heiko's data folder", display(rest, 80))
    } else if folder == "repository" {
        "reading heiko's folder for the repository".to_owned()
    } else if let Some(rest) = under("repository") {
        format!(
            "reading `{}` in heiko's folder for the repository",
            display(rest, 80)
        )
    } else if is_private_path(folder) {
        "reading files in [redacted-path]".to_owned()
    } else {
        format!("reading files in `{}`", display(folder, 80))
    }
}

fn steps_in_from_json(declaration: &Value) -> Vec<String> {
    let mut seams = Vec::new();
    if let Some(tools) = declaration.get("tools").and_then(Value::as_array) {
        for tool in tools {
            if let Some(name) = tool.get("name").and_then(Value::as_str) {
                seams.push(format!("the {} tool", display(name, 80)));
            }
        }
    }
    if let Some(hooks) = declaration.get("hooks").and_then(Value::as_object) {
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
    if let Some(commands) =
        declaration.get("commands").and_then(Value::as_array)
    {
        for cmd in commands {
            if let Some(name) = cmd.get("name").and_then(Value::as_str) {
                seams.push(format!("the /{} command", display(name, 80)));
            }
        }
    }
    if declaration
        .get("listed_commands")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        seams.push("listing slash commands".to_owned());
    }
    if let Some(jobs) = declaration.get("jobs").and_then(Value::as_array) {
        for job in jobs {
            if let Some(name) = job.get("name").and_then(Value::as_str) {
                seams.push(format!("the {} job", display(name, 80)));
            }
        }
    }
    if let Some(fills) = declaration.get("fills").and_then(Value::as_array) {
        for slot in fills.iter().filter_map(Value::as_str) {
            seams.push(format!("filling {}", display(slot, 80)));
        }
    }
    if let Some(keys) = declaration.get("keys").and_then(Value::as_object) {
        for key in keys.keys() {
            seams.push(format!("the {} key", display(key, 40)));
        }
    }
    seams.truncate(MAX_ITEMS);
    seams
}

fn reaches_from_json(declaration: &Value, plugin: &str) -> Vec<String> {
    let Some(uses) = declaration.get("uses").and_then(Value::as_object) else {
        return Vec::new();
    };
    let flag = |k: &str| uses.get(k).and_then(Value::as_bool).unwrap_or(false);
    let str_list = |k: &str| {
        uses.get(k)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
    };
    let mut out = Vec::new();
    for tool in str_list("tools") {
        out.push(format!("the `{}` tool", display(tool, 80)));
    }
    for (key, label) in [
        ("archive", "files of what it cuts"),
        ("decide", "The decider"),
        ("infer", "`infer`"),
        ("store", "a store of its own"),
        ("transcript", "reading the run's conversation"),
    ] {
        if flag(key) {
            out.push(label.into());
        }
    }
    for folder in str_list("files") {
        out.push(folder_words(folder));
    }
    for folder in str_list("writes") {
        if !is_own_folder(plugin, folder) {
            out.push(folder_words(folder).replacen("reading", "writing", 1));
        }
    }
    for (key, label) in [
        ("chats", "waking chats"),
        ("agents", "reaching autonomous agents"),
    ] {
        if flag(key) {
            out.push(label.into());
        }
    }
    for host in str_list("network") {
        out.push(format!("reaching `{}`", display(host, 120)));
    }
    for secret in str_list("secrets") {
        out.push(format!("the secret `{}`", display(secret, 80)));
    }
    out.truncate(MAX_ITEMS);
    out
}

fn has_local_plugin_settings(
    state: &RuneShellState,
    params: &BTreeMap<String, String>,
) -> bool {
    let Some(erased) = registry().get(LUAU_PLUGINS_MANAGER) else {
        return false;
    };
    let (drawn, _) =
        plugins::with_plugin(state, erased.as_ref(), None, params, |p, env| {
            p.draw_settings(env)
        });
    drawn.is_some()
}

fn project_package_summary(
    entry: &Value,
) -> Option<(Value, String, &'static str)> {
    let name = entry.get("name")?.as_str()?.trim();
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
    let approval_digest =
        json_str(entry, "approval_digest").filter(|d| !d.is_empty());

    let standing_obj = entry.get("standing");
    let (standing, standing_label) =
        match standing_obj.and_then(|s| json_str(s, "state")) {
            Some("active") => ("active", "active"),
            Some("waiting") => ("waiting", "waiting for you"),
            Some("failing") => ("failing", "tests failing"),
            Some("disabled") => ("disabled", "disabled"),
            _ => ("broken", "does not load"),
        };

    let grown: Vec<String> = if standing == "waiting" {
        standing_grown(standing_obj)
            .into_iter()
            .take(MAX_ITEMS)
            .map(|item| sanitize_plugin_diagnostic(&item, 160))
            .collect()
    } else {
        Vec::new()
    };

    let keeps_earlier = json_bool(entry, "keeps_earlier");
    let built_in = json_bool(entry, "built_in");
    let overrides_built_in = json_bool(entry, "overrides_built_in");

    let tests = entry
        .get("tests")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let total_tests = tests.len();
    let passed_tests = tests.iter().filter(|t| json_bool(t, "passed")).count();
    let failed_tests = total_tests.saturating_sub(passed_tests);

    let id = plugin_entry_id(entry);
    let has_approval = standing == "waiting" && approval_digest.is_some();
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
        &grown,
        has_approval,
    ));

    let summary = json!({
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
        "grown": grown,
        "has_approval": has_approval,
    });
    Some((summary, name.to_owned(), standing))
}

fn capture_plugin_details(state: &RuneShellState) -> Option<Value> {
    let expanded_tests: BTreeSet<String> = local_ui_get_or_default(
        state,
        PLUGIN_DETAILS_UI_NAMESPACE,
        PLUGIN_DETAILS_EXPANDED_KEY,
    );
    let (mut view, pending_settings) = state.with_workspace(|workspace| {
        let Route::Plugin {
            plugin,
            page,
            params,
        } = workspace.route()
        else {
            return None;
        };
        if plugin != LUAU_PLUGINS_MANAGER
            || page != LUAU_PLUGINS_PAGE
            || params.contains_key("page")
        {
            return None;
        }

        let managed = catalog_plugin_data_raw(workspace, LUAU_PLUGINS_MANAGER);
        let raw_entries = managed
            .and_then(|data| data.get("plugins"))
            .and_then(Value::as_array);
        let requested_entry = params.get(ENTRY).map(String::as_str);
        let requested_id = params.get(PACKAGE_ID_PARAM).map(String::as_str);

        if let Some(entry_name) = requested_entry
            && let Some(entries) = raw_entries
            && let Some(found) = entries.iter().find(|entry| {
                entry.get("name").and_then(Value::as_str) == Some(entry_name)
                    && requested_id
                        .is_none_or(|wanted| plugin_entry_id(entry) == wanted)
            })
            && found
                .get("app")
                .and_then(|app| app.get("page"))
                .is_some_and(|p| !p.is_null())
        {
            return None;
        }

        let overview_error = managed
            .and_then(|data| data.get("error"))
            .and_then(Value::as_str)
            .filter(|err| !err.trim().is_empty())
            .map(|err| sanitize_plugin_diagnostic(err, 240));

        let mut packages = Vec::new();
        let mut active_count = 0usize;
        let mut waiting_count = 0usize;
        let mut failing_count = 0usize;
        let mut disabled_count = 0usize;
        let mut matched_raw: Option<(&Value, Value, String)> = None;

        if let Some(entries) = raw_entries {
            for entry in entries.iter().take(MAX_PACKAGES) {
                let Some((summary, name, standing)) =
                    project_package_summary(entry)
                else {
                    continue;
                };
                match standing {
                    "active" => active_count += 1,
                    "waiting" => waiting_count += 1,
                    "failing" | "broken" => failing_count += 1,
                    "disabled" => disabled_count += 1,
                    _ => {}
                }
                let id = summary["id"].as_str().unwrap_or_default();
                if let Some(entry_name) = requested_entry
                    && matched_raw.is_none()
                    && name == entry_name
                    && requested_id.is_none_or(|wanted| id == wanted)
                {
                    matched_raw = Some((entry, summary.clone(), name));
                }
                packages.push(summary);
            }
        }

        let mut pending_settings = None;
        let detail = if let Some(entry_name) = requested_entry {
            if let Some((raw, summary, summary_name)) = matched_raw {
                let broken_error = raw
                    .get("standing")
                    .and_then(|standing| {
                        (standing.get("state").and_then(Value::as_str)
                            == Some("broken"))
                        .then(|| standing.get("error").and_then(Value::as_str))
                        .flatten()
                    })
                    .filter(|err| !err.trim().is_empty())
                    .map(|err| sanitize_plugin_diagnostic(err, 320));

                let declaration = raw.get("declaration");
                let steps_in =
                    declaration.map(steps_in_from_json).unwrap_or_default();
                let reaches = declaration
                    .map(|decl| reaches_from_json(decl, &summary_name))
                    .unwrap_or_default();

                let pkg_id = summary["id"].as_str().unwrap_or_default();
                let tests: Vec<Value> = raw
                    .get("tests")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .take(MAX_TESTS)
                    .enumerate()
                    .map(|(index, test)| {
                        let raw_file = test
                            .get("file")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        let file = sanitize_test_file(raw_file);
                        let name = display(
                            test.get("name")
                                .and_then(Value::as_str)
                                .unwrap_or_default(),
                            160,
                        );
                        let passed = test
                            .get("passed")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let error = test
                            .get("error")
                            .and_then(Value::as_str)
                            .filter(|err| !err.trim().is_empty())
                            .map(|err| sanitize_plugin_diagnostic(err, 320));
                        let id = digest((pkg_id, index, &file, &name));
                        json!({
                            "id": id,
                            "file": file,
                            "name": name,
                            "passed": passed,
                            "error": error,
                            "expanded": expanded_tests.contains(&id),
                        })
                    })
                    .collect();

                let declares_settings = declaration
                    .and_then(|decl| decl.get("settings"))
                    .is_some_and(|val| !val.is_null());
                let declares_secrets = declaration
                    .and_then(|decl| decl.get("uses"))
                    .and_then(|uses| uses.get("secrets"))
                    .and_then(Value::as_array)
                    .is_some_and(|secrets| !secrets.is_empty());
                if declares_settings || declares_secrets {
                    let mut settings_params = params.clone();
                    settings_params.insert(ENTRY.to_owned(), summary_name);
                    pending_settings = Some(settings_params);
                }

                Some(json!({
                    "package": summary,
                    "broken_error": broken_error,
                    "steps_in": steps_in,
                    "reaches": reaches,
                    "tests": tests,
                    "has_settings_slot": false,
                    "missing_entry": Value::Null,
                }))
            } else {
                Some(json!({
                    "package": Value::Null,
                    "broken_error": Value::Null,
                    "steps_in": [],
                    "reaches": [],
                    "tests": [],
                    "has_settings_slot": false,
                    "missing_entry": display(entry_name, 128),
                }))
            }
        } else {
            None
        };

        let total = packages.len();
        let revision = digest((
            REPO_LABEL,
            &overview_error,
            &packages,
            &detail,
            requested_entry,
            requested_id,
        ));
        let view = json!({
            "revision": revision,
            "repo_label": REPO_LABEL,
            "overview_error": overview_error,
            "total": total,
            "active_count": active_count,
            "waiting_count": waiting_count,
            "failing_count": failing_count,
            "disabled_count": disabled_count,
            "packages": packages,
            "detail": detail,
        });
        Some((view, pending_settings))
    })?;

    if let Some(settings_params) = pending_settings
        && has_local_plugin_settings(state, &settings_params)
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
pub(crate) struct McpCorrelationKey {
    pub(crate) window_id: String,
    pub(crate) scope: McpScope,
    pub(crate) request_id: String,
    pub(crate) submitted_version: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct McpPendingSave {
    pub(crate) correlation: McpCorrelationKey,
    pub(crate) abandoned: bool,
    pub(crate) acked: bool,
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

fn management_available(state: &RuneShellState) -> bool {
    !state.phone_preview
        && !cfg!(any(target_os = "android", target_os = "ios"))
        && state.remote_connection().is_none()
}

pub(crate) fn mcp_route_project(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<Option<String>> {
    let Route::Plugin {
        plugin,
        page,
        params,
    } = workspace.route()
    else {
        return None;
    };
    if plugin != MCP_PLUGIN
        || page != MCP_SERVERS_PAGE
        || (management_available(state)
            && params.get("manage").is_some_and(|value| value == "true"))
    {
        return None;
    }
    Some(
        params
            .get("project")
            .filter(|project| !project.is_empty())
            .cloned(),
    )
}

pub(crate) fn mcp_scoped_plugin_data<'a>(
    state: &RuneShellState,
    workspace: &'a HeadlessWorkspace,
    project: Option<&str>,
) -> Option<&'a Value> {
    if plugin_scope_denied(state, workspace, MCP_PLUGIN) {
        return None;
    }
    let catalog = &workspace.synced.catalog;
    match project {
        None => catalog.plugin_data.get(MCP_PLUGIN).map(|v| v.json()),
        Some(project) => {
            let active = workspace.active_project_id();
            let row = catalog
                .listed_projects()
                .find(|row| row.id.as_str() == project)?;
            if !active
                .as_ref()
                .is_some_and(|active| active.as_str() == project)
            {
                return None;
            }
            row.plugins.get(MCP_PLUGIN).map(|v| v.json())
        }
    }
}

pub(crate) fn mcp_editor_state_key(scope: &McpScope) -> String {
    format!("{MCP_EDITOR_STATE_PREFIX}{}", scope.key_suffix())
}

pub(crate) fn mcp_name_input_key(scope: &McpScope) -> String {
    plugin_input_key(
        MCP_PLUGIN,
        &format!("{MCP_NAME_INPUT_PREFIX}{}", scope.key_suffix()),
        true,
    )
}

pub(crate) fn mcp_entry_input_key(scope: &McpScope) -> String {
    plugin_input_key(
        MCP_PLUGIN,
        &format!("{MCP_ENTRY_INPUT_PREFIX}{}", scope.key_suffix()),
        true,
    )
}

pub(crate) fn mcp_removal_transient_key(scope: &McpScope) -> String {
    format!("{MCP_PENDING_REMOVAL_KEY}.{}", scope.key_suffix())
}

fn editable_servers_from(data: Option<&Value>) -> Vec<String> {
    let Some(servers) = data.and_then(|v| v["servers"].as_array()) else {
        return Vec::new();
    };
    let mut names: Vec<String> = servers
        .iter()
        .filter(|row| row["defined"].as_str() == Some("settings"))
        .filter_map(|row| row["name"].as_str())
        .filter(|name| valid_server_name(name))
        .map(str::to_owned)
        .collect();
    names.sort_unstable();
    names.dedup();
    names.truncate(MAX_EDITABLE_SERVERS);
    names
}

fn capture_mcp_editor(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<Value> {
    let project = mcp_route_project(state, workspace)?;
    let scope =
        project.map_or(McpScope::Global, |p| McpScope::Project { project: p });
    let data = mcp_scoped_plugin_data(state, workspace, scope.project());
    if matches!(scope, McpScope::Project { .. }) && data.is_none() {
        let active = workspace.active_project_id();
        let listed = workspace
            .synced
            .catalog
            .listed_projects()
            .any(|row| Some(row.id.as_str()) == scope.project());
        if !listed || active.as_ref().map(|p| p.as_str()) != scope.project() {
            return None;
        }
    }

    let window_id = workspace.replica().to_string();
    let offline = state.remote_connection() == Some(false);
    let editable_servers = editable_servers_from(data);
    let scoped: McpScopedEditorState = local_ui_get_or_default(
        state,
        MCP_PLUGIN,
        &mcp_editor_state_key(&scope),
    );

    let dirty = if scoped.mode.is_some() {
        let current_name =
            plugin_input_text(state, &mcp_name_input_key(&scope));
        let current_entry =
            plugin_input_text(state, &mcp_entry_input_key(&scope));
        digest((current_name.as_str(), current_entry.as_str()))
            != scoped.initial_digest
    } else {
        false
    };

    let native_editor_slot =
        scoped.mode.is_some().then(|| MCP_ENTRY_SLOT.to_owned());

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
    workspace: &HeadlessWorkspace,
    scope: &McpScope,
    offline: bool,
) -> Vec<McpRowCaps> {
    let Some(raw) = mcp_scoped_plugin_data(state, workspace, scope.project())
    else {
        return Vec::new();
    };
    let Some(servers) = raw["servers"].as_array() else {
        return Vec::new();
    };
    let pending_count = raw["pending"].as_array().map_or(0, Vec::len);
    if servers.len().saturating_add(pending_count) > MAX_MCP_SERVERS {
        return Vec::new();
    }
    let in_project = matches!(scope, McpScope::Project { .. });
    let mut rows: Vec<McpRowCaps> = servers
        .iter()
        .filter_map(|raw_row| {
            let row: McpServerRow =
                serde_json::from_value(raw_row.clone()).ok()?;
            if !valid_server_name(&row.name) {
                return None;
            }
            let defined = row.defined.as_deref();
            if !matches!(defined, Some("repo" | "settings" | "user") | None) {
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
    workspace: &HeadlessWorkspace,
) -> Option<Value> {
    let project = mcp_route_project(state, workspace)?;
    let scope =
        project.map_or(McpScope::Global, |p| McpScope::Project { project: p });
    let offline = state.remote_connection() == Some(false);
    let rows = mcp_action_rows(state, workspace, &scope, offline);
    let rows_revision = digest((&scope, offline, &rows));
    let pending_removal: Option<McpPendingRemoval> =
        local_ui_get::<McpPendingRemoval>(
            state,
            MCP_PLUGIN,
            &mcp_removal_transient_key(&scope),
        )
        .filter(|pending| {
            pending.scope == scope
                && is_valid_entry_hash(&pending.entry_hash)
                && rows.iter().any(|row| {
                    row.server_id == pending.server_id
                        && row.name == pending.name
                        && row.scope == scope
                        && row.entry_hash == pending.entry_hash
                })
        });
    let revision = digest((&rows_revision, &pending_removal));

    Some(json!({
        "scope": scope,
        "revision": revision,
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
            | "authorization"
            | "auth"
            | "token"
            | "access_token"
            | "refresh_token"
            | "id_token"
            | "secret"
            | "client_secret"
            | "password"
            | "passwd"
            | "api_key"
            | "apikey"
            | "bearer"
            | "cookie"
            | "set-cookie"
            | "credentials"
            | "credential"
            | "private_key"
            | "x-api-key"
    ) || lower.contains("secret")
        || lower.contains("token")
        || lower.contains("password")
        || lower.contains("passwd")
        || lower.contains("api_key")
        || lower.contains("apikey")
        || lower.contains("authorization")
}

fn sanitize_mcp_text(raw: &str, max_bytes: usize) -> (String, bool) {
    let mut cleaned = String::with_capacity(raw.len().min(max_bytes));
    let mut truncated = false;
    for ch in raw.chars() {
        if ch.is_control() && !matches!(ch, '\n' | '\t') {
            continue;
        }
        if cleaned.len() + ch.len_utf8() > max_bytes {
            truncated = true;
            break;
        }
        cleaned.push(ch);
    }
    let lower = cleaned.to_ascii_lowercase();
    if lower.contains("bearer ")
        || lower.contains("authorization:")
        || lower.contains("x-api-key")
    {
        return ("[redacted]".to_owned(), true);
    }
    (cleaned, truncated)
}

fn sanitize_mcp_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                if is_sensitive_key(k) {
                    continue;
                }
                out.insert(k.clone(), sanitize_mcp_value(v));
            }
            Value::Object(out)
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(sanitize_mcp_value).collect())
        }
        Value::String(s) => {
            let (safe, _) = sanitize_mcp_text(s, MAX_MCP_PAIR_VALUE_BYTES);
            Value::String(safe)
        }
        other => other.clone(),
    }
}

fn sanitize_transport(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some((base, _)) = trimmed.split_once('?') {
        base.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn sanitize_entry_preview(entry: &Value, max_bytes: usize) -> (String, bool) {
    if entry.is_null() {
        return (String::new(), false);
    }
    let safe = sanitize_mcp_value(entry);
    let rendered = serde_json::to_string(&safe).unwrap_or_default();
    sanitize_mcp_text(&rendered, max_bytes)
}

fn summary_with_sign_in(
    servers: usize,
    connected: Option<usize>,
    sign_in: usize,
    pending: usize,
) -> String {
    let mut parts = vec![match servers {
        0 => "no servers".to_owned(),
        1 => "1 server".to_owned(),
        n => format!("{n} servers"),
    }];
    if let Some(connected) = connected.filter(|_| servers > 0) {
        parts.push(format!("{connected} connected"));
    }
    match sign_in {
        0 => {}
        1 => parts.push("1 needs sign-in".to_owned()),
        n => parts.push(format!("{n} need sign-in")),
    }
    match pending {
        0 => {}
        1 => parts.push("1 needs approval".to_owned()),
        n => parts.push(format!("{n} need approval")),
    }
    parts.join(" · ")
}

fn project_mcp_status(raw: &Value) -> Option<Value> {
    let servers = raw["servers"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let pending = raw["pending"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if servers.is_empty() && pending.is_empty() {
        return None;
    }
    let started = raw["started"].as_bool().unwrap_or(false);
    let count_state = |state: &str| {
        servers
            .iter()
            .filter(|row| row["state"].as_str() == Some(state))
            .count()
    };
    let connected = count_state("connected");
    let needs_sign_in = count_state(NEEDS_AUTH);
    let failed = count_state("failed");

    let tone = if !pending.is_empty() || needs_sign_in > 0 {
        "warn"
    } else if failed > 0 {
        "danger"
    } else {
        "quiet"
    };

    Some(json!({
        "owner": MCP_PLUGIN,
        "state": summary_with_sign_in(
            servers.len(),
            started.then_some(connected),
            needs_sign_in,
            pending.len(),
        ),
        "tone": tone,
    }))
}

fn project_mcp_inbox(project: &str, raw: &Value) -> Vec<Value> {
    let Some(pending) = raw["pending"].as_array() else {
        return Vec::new();
    };
    let mut items = Vec::new();
    let mut seen = BTreeSet::new();
    for row in pending {
        if items.len() >= MAX_MCP_PENDING {
            break;
        }
        if row["later"].as_bool() == Some(true) {
            continue;
        }
        let Some(server) =
            row["name"].as_str().filter(|n| valid_server_name(n))
        else {
            continue;
        };
        let Some(hash) = row["hash"].as_str().filter(|h| !h.is_empty()) else {
            continue;
        };
        let item_id = format!("server:{server}:{hash}");
        if !seen.insert(item_id.clone()) {
            continue;
        }
        let repo = display(row["repo"].as_str().unwrap_or_default(), 120);
        let transport = display(
            &sanitize_transport(row["transport"].as_str().unwrap_or_default()),
            200,
        );
        let (entry_preview, _) = sanitize_entry_preview(
            row.get("entry").unwrap_or(&Value::Null),
            MAX_MCP_ENTRY_PREVIEW_BYTES,
        );
        items.push(json!({
            "item_id": item_id,
            "project": project,
            "server": server,
            "repo": repo,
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

    let detail_str = |key: &str| {
        details
            .and_then(|d| d.get(key))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };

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
            if server.is_empty() {
                "withdrawn/unknown".to_owned()
            } else {
                format!("withdrawn/{server}")
            }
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
    .filter(|(key, _, _)| annotations[*key].as_bool() == Some(true))
    .map(|(_, label, tone)| json!({ "label": label, "tone": tone }))
    .collect();

    let failed = result.filter(|r| r.error).map(|r| {
        let first_line = r.text.lines().next().unwrap_or_default();
        let (safe, _) = sanitize_mcp_text(first_line, 240);
        safe
    });

    let structured = details
        .and_then(|d| d.get("structuredContent"))
        .map(sanitize_mcp_value)
        .map(|safe| serde_json::to_string_pretty(&safe).unwrap_or_default());

    let (body_kind, preview, pairs, truncated) = if let Some(structured_text) =
        structured
    {
        let (safe, trunc) =
            sanitize_mcp_text(&structured_text, MAX_MCP_PREVIEW_BYTES);
        let kind = if failed.is_some() {
            "error"
        } else {
            "structured"
        };
        (kind, safe, Vec::new(), trunc)
    } else if let Some(res) = result.filter(|r| !r.text.is_empty()) {
        let (safe, trunc) = sanitize_mcp_text(&res.text, MAX_MCP_PREVIEW_BYTES);
        let kind = if res.error { "error" } else { "text" };
        (kind, safe, Vec::new(), trunc)
    } else if result.is_none()
        && let Some(partial) = card.data.partial.as_deref()
        && !partial.is_empty()
    {
        let (safe, trunc) = sanitize_mcp_text(partial, MAX_MCP_PREVIEW_BYTES);
        ("partial", safe, Vec::new(), trunc)
    } else if let Some(obj) = card.data.args.as_object() {
        let mut pairs = Vec::new();
        let mut truncated = false;
        for (k, v) in obj {
            if is_sensitive_key(k) {
                continue;
            }
            if pairs.len() >= MAX_MCP_PAIRS {
                truncated = true;
                break;
            }
            let safe_v = sanitize_mcp_value(v);
            let raw_str = match &safe_v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let (val, val_trunc) =
                sanitize_mcp_text(&raw_str, MAX_MCP_PAIR_VALUE_BYTES);
            if val_trunc {
                truncated = true;
            }
            pairs.push(json!({ "key": display(k, 80), "value": val }));
        }
        let kind = if failed.is_some() { "error" } else { "args" };
        (kind, String::new(), pairs, truncated)
    } else if failed.is_some() {
        ("error", String::new(), Vec::new(), false)
    } else {
        ("args", String::new(), Vec::new(), false)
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
    workspace: &HeadlessWorkspace,
    selected: &SelectedRun<'_>,
) -> Option<Value> {
    if state
        .plugins
        .iter()
        .any(|plugin| plugin.name == MCP_PLUGIN && !plugin.enabled)
    {
        return None;
    }
    let connection = state.remote_connection();
    if connection.is_some()
        && (state.client_scope.is_none()
            || state.client_scope.as_ref() != workspace.client_peer())
    {
        return None;
    }

    let catalog = &workspace.synced.catalog;
    let run = selected.run();
    let active_project =
        run.map(|r| r.project.as_str().to_owned()).or_else(|| {
            workspace
                .active_project_id()
                .map(|id| id.as_str().to_owned())
        });

    let listed_project = active_project.as_deref().and_then(|pid| {
        catalog.listed_projects().find(|row| row.id.as_str() == pid)
    });

    let project = listed_project.map(|row| row.id.as_str().to_owned());
    let project_raw =
        listed_project.and_then(|row| row.plugins.get(MCP_PLUGIN));
    let global_raw = catalog.plugin_data.get(MCP_PLUGIN);
    let effective_raw = project_raw.or(global_raw);

    let sidebar = project.as_ref().map(|pid| {
        json!({
            "project": pid,
            "label": "MCP servers",
            "target_page": MCP_SERVERS_PAGE,
        })
    });
    let status = effective_raw.and_then(|v| project_mcp_status(v.json()));
    let inbox = match (project.as_deref(), project_raw) {
        (Some(pid), Some(raw)) => project_mcp_inbox(pid, raw.json()),
        _ => Vec::new(),
    };

    let mut live_server_ids = BTreeMap::new();
    let mut listed_tools = BTreeMap::new();
    if let Some(servers) =
        effective_raw.and_then(|raw| raw.json()["servers"].as_array())
    {
        for row in servers {
            let Some(name) =
                row["name"].as_str().filter(|n| valid_server_name(n))
            else {
                continue;
            };
            live_server_ids
                .insert(name.to_owned(), format!("configured/{name}"));
            if let Some(tool_rows) = row["tools"].as_array() {
                for tool_row in tool_rows {
                    let Some(full_name) = tool_row["name"].as_str() else {
                        continue;
                    };
                    listed_tools.insert(
                        full_name.to_owned(),
                        ListedToolMeta {
                            server: name.to_owned(),
                            tool: tool_row["tool"]
                                .as_str()
                                .unwrap_or_default()
                                .to_owned(),
                            annotations: tool_row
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
        let mut seen_calls = BTreeSet::new();
        for item in &run.items {
            if cards.len() >= MAX_MCP_CARDS {
                break;
            }
            let Item::Tool(card) = item else {
                continue;
            };
            if !card.tool.starts_with("mcp__")
                || !seen_calls.insert(card.call_id.clone())
            {
                continue;
            }
            cards.push(project_mcp_tool_card(
                card,
                &live_server_ids,
                &listed_tools,
            ));
        }
    }

    let revision = digest((&project, &sidebar, &status, &inbox, &cards));
    Some(json!({
        "revision": revision,
        "project": project,
        "sidebar": sidebar,
        "status": status,
        "inbox": inbox,
        "cards": cards,
    }))
}

// ---------------------------------------------------------------------------
// 10. direnv_settings
// ---------------------------------------------------------------------------

pub(crate) fn direnv_live_asked_digests(
    workspace: &HeadlessWorkspace,
    scope_project: Option<&str>,
) -> BTreeMap<(String, String), String> {
    let mut digests: BTreeMap<(String, String), (String, String)> =
        BTreeMap::new();
    for run in &workspace.synced.runs {
        if !run.status.is_live() {
            continue;
        }
        let project_id = run.project.0.as_str();
        if scope_project.is_some_and(|scope| scope != project_id) {
            continue;
        }
        let Some(raw) = run.plugin_states.get(DIRENV_PLUGIN) else {
            continue;
        };
        let Ok(state) =
            serde_json::from_value::<DirenvRunState>(raw.json().clone())
        else {
            continue;
        };
        let Some(DirenvRecord::Asked { repo, envrc }) = state.now else {
            continue;
        };
        if repo.is_empty() {
            continue;
        }
        let content_digest = digest(("envrc-asked", project_id, &repo, envrc));
        let key = (project_id.to_owned(), repo);
        let run_id = run.id.0.as_ref();
        match digests.get_mut(&key) {
            Some((best_run, best_digest)) if run_id < best_run.as_str() => {
                *best_run = run_id.to_owned();
                *best_digest = content_digest;
            }
            Some(_) => {}
            None => {
                digests.insert(key, (run_id.to_owned(), content_digest));
            }
        }
    }
    digests
        .into_iter()
        .map(|(key, (_, content_digest))| (key, content_digest))
        .collect()
}

fn direnv_repo_label(
    workspace: &HeadlessWorkspace,
    project_id: &str,
    repo_id: &str,
    data: &DirenvProjectData,
) -> String {
    if let Some(explicit) = data.labels.get(repo_id) {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return display(trimmed, 120);
        }
    }
    if let Some(repo) = workspace.synced.catalog.repos.iter().find(|repo| {
        repo.project.0 == project_id
            && repo.id.0 == repo_id
            && !repo.name.trim().is_empty()
    }) {
        return display(repo.name.trim(), 120);
    }
    display(repo_id, 120)
}

fn capture_direnv_settings(workspace: &HeadlessWorkspace) -> Option<Value> {
    let Route::Plugin {
        plugin,
        page,
        params,
    } = workspace.route()
    else {
        return None;
    };
    if plugin != DIRENV_PLUGIN || page != DIRENV_SETTINGS_PAGE {
        return None;
    }

    let scope_project = params
        .get(PROJECT_PARAM)
        .filter(|project| !project.is_empty())
        .cloned();
    let catalog = &workspace.synced.catalog;
    let stored: DirenvStoredSettings = catalog_settings_or_default(
        workspace,
        DIRENV_PLUGIN,
        scope_project.as_deref(),
    );
    let asked_digests =
        direnv_live_asked_digests(workspace, scope_project.as_deref());

    let mut direnv_available = true;
    let mut seen = BTreeSet::new();
    let mut rows_meta: Vec<(String, String, String, bool, String)> = Vec::new();

    for project in &catalog.projects {
        let project_id = project.id.0.as_str();
        if scope_project
            .as_deref()
            .is_some_and(|scope| scope != project_id)
        {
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
        for repo_id in &data.envrc {
            if repo_id.is_empty()
                || rows_meta.len() >= MAX_DIRENV_REPOS
                || !seen.insert((project_id.to_owned(), repo_id.clone()))
            {
                continue;
            }
            let enabled = stored.repos.get(repo_id).copied() == Some(true);
            let label =
                direnv_repo_label(workspace, project_id, repo_id, &data);
            let content_digest = data
                .digests
                .get(repo_id)
                .filter(|d| !d.is_empty())
                .cloned()
                .or_else(|| {
                    asked_digests
                        .get(&(project_id.to_owned(), repo_id.clone()))
                        .cloned()
                })
                .unwrap_or_else(|| digest(("envrc-repo", project_id, repo_id)));
            rows_meta.push((
                project_id.to_owned(),
                repo_id.clone(),
                label,
                enabled,
                content_digest,
            ));
        }
    }

    let has_review_slot = rows_meta.iter().any(|(pid, rid, _, _, _)| {
        asked_digests.contains_key(&(pid.clone(), rid.clone()))
    });

    let rows: Vec<Value> = rows_meta
        .into_iter()
        .map(|(project_id, repo_id, label, enabled, content_digest)| {
            let revision = digest((
                &project_id,
                &repo_id,
                enabled,
                &content_digest,
                direnv_available,
            ));
            json!({
                "project_id": project_id,
                "repo_id": repo_id,
                "label": label,
                "enabled": enabled,
                "content_digest": content_digest,
                "revision": revision,
            })
        })
        .collect();

    let revision =
        digest((&scope_project, direnv_available, &rows, has_review_slot));
    Some(json!({
        "revision": revision,
        "scope_project": scope_project,
        "direnv_available": direnv_available,
        "rows": rows,
        "has_review_slot": has_review_slot,
    }))
}

// ---------------------------------------------------------------------------
// 11. direnv_contributions
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct DirenvActiveReview {
    project_id: String,
    repo: String,
    content_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct DirenvDecidedRecord {
    content_digest: String,
    load: bool,
}

pub(crate) fn read_direnv_run_record(run: &RunView) -> Option<DirenvRecord> {
    let raw = run.plugin_states.get(DIRENV_PLUGIN)?;
    let parsed: DirenvRunState =
        serde_json::from_value(raw.json().clone()).ok()?;
    parsed.now
}

fn read_direnv_project_data(
    workspace: &HeadlessWorkspace,
    project_id: &str,
) -> Option<DirenvProjectData> {
    let raw = workspace
        .synced
        .catalog
        .projects
        .iter()
        .find(|project| !project.hidden && project.id.as_str() == project_id)
        .and_then(|project| project.plugins.get(DIRENV_PLUGIN))?;
    serde_json::from_value(raw.json().clone()).ok()
}

fn is_direnv_decided(
    state: &RuneShellState,
    project_id: &str,
    repo: &str,
    content_digest: &str,
) -> bool {
    local_ui_get::<DirenvDecidedRecord>(
        state,
        DIRENV_UI_NAMESPACE,
        &format!("{DIRENV_DECIDED_PREFIX}{project_id}\u{1f}{repo}"),
    )
    .is_some_and(|record| record.content_digest == content_digest)
}

fn capture_direnv_contributions(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<Value> {
    let active_review: Option<DirenvActiveReview> =
        local_ui_get(state, DIRENV_UI_NAMESPACE, DIRENV_ACTIVE_REVIEW_KEY);
    let active_project = workspace.active_project_id().map(|id| id.0.clone());

    let mut banner = json!({ "kind": "none" });
    let mut composer_pending: Option<Value> = None;
    let mut composer_target: Option<(String, String, String)> = None;

    if let Route::Run(run_id) = workspace.route()
        && let Some(run) =
            workspace.synced.runs.iter().find(|r| r.id == *run_id)
        && let Some(record) = read_direnv_run_record(run)
    {
        let live = run.status.is_live();
        let run_str = run.id.0.to_string();
        let run_project = run.project.0.clone();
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
                    "output_preview": display(&output, MAX_OUTPUT_PREVIEW_BYTES),
                });
            }
            DirenvRecord::Asked { repo, envrc }
                if live
                    && !repo.trim().is_empty()
                    && active_project
                        .as_deref()
                        .is_none_or(|proj| proj == run_project) =>
            {
                let content_digest =
                    envrc_content_digest(&run_project, &repo, &envrc);
                if !is_direnv_decided(
                    state,
                    &run_project,
                    &repo,
                    &content_digest,
                ) {
                    let inbox_item_id = format!("envrc:{repo}");
                    let revision = digest((
                        &run_project,
                        &repo,
                        &run_str,
                        &content_digest,
                        &inbox_item_id,
                    ));
                    composer_pending = Some(json!({
                        "project_id": run_project,
                        "repo": repo,
                        "run_id": run_str,
                        "content_digest": content_digest,
                        "revision": revision,
                        "inbox_item_id": inbox_item_id,
                    }));
                    composer_target = Some((run_project, repo, content_digest));
                }
            }
            _ => {}
        }
    }

    let mut asked_by_repo: BTreeMap<String, (String, String)> = BTreeMap::new();
    if let Some(project_id) = active_project.as_deref() {
        for run in &workspace.synced.runs {
            if !run.status.is_live() || run.project.as_str() != project_id {
                continue;
            }
            let Some(DirenvRecord::Asked { repo, envrc }) =
                read_direnv_run_record(run)
            else {
                continue;
            };
            if repo.trim().is_empty() {
                continue;
            }
            let run_str = run.id.0.to_string();
            match asked_by_repo.get_mut(&repo) {
                Some((best_run, best_envrc)) => {
                    if run_str < *best_run {
                        *best_run = run_str;
                        *best_envrc = envrc;
                    }
                }
                None => {
                    asked_by_repo.insert(repo, (run_str, envrc));
                }
            }
        }
    }

    let mut inbox_pending = Vec::new();
    let mut inbox_targets: Vec<(String, String, String)> = Vec::new();
    if let Some(project_id) = active_project.as_deref() {
        for (repo, (run_id, envrc)) in asked_by_repo {
            if inbox_pending.len() >= MAX_INBOX_PENDING {
                break;
            }
            let content_digest =
                envrc_content_digest(project_id, &repo, &envrc);
            if is_direnv_decided(state, project_id, &repo, &content_digest) {
                continue;
            }
            let inbox_item_id = format!("envrc:{repo}");
            let revision = digest((
                project_id,
                &repo,
                &run_id,
                &content_digest,
                &inbox_item_id,
            ));
            inbox_pending.push(json!({
                "project_id": project_id,
                "repo": repo,
                "run_id": run_id,
                "content_digest": content_digest,
                "revision": revision,
                "inbox_item_id": inbox_item_id,
            }));
            inbox_targets.push((project_id.to_owned(), repo, content_digest));
        }
    }

    let settings: DirenvStoredSettings =
        catalog_settings_or_default(workspace, DIRENV_PLUGIN, None);
    let mut menu_project = None;
    let mut direnv_installed = false;
    let mut menu_repos = Vec::new();
    if let Some(project_id) = active_project.as_deref()
        && let Some(data) = read_direnv_project_data(workspace, project_id)
    {
        direnv_installed = data.direnv;
        if !data.envrc.is_empty() {
            menu_project = Some(project_id.to_owned());
            for repo in data.envrc.into_iter().take(MAX_MENU_REPOS) {
                let enabled = settings.repos.get(&repo) == Some(&true);
                let revision =
                    digest((project_id, &repo, enabled, direnv_installed));
                menu_repos.push(json!({
                    "project_id": project_id,
                    "repo": repo,
                    "enabled": enabled,
                    "revision": revision,
                }));
            }
        }
    }

    let has_review_slot = active_review.as_ref().is_some_and(|active| {
        active_project
            .as_deref()
            .is_none_or(|proj| proj == active.project_id)
            && composer_target.iter().chain(inbox_targets.iter()).any(
                |(p, r, d)| {
                    p == &active.project_id
                        && r == &active.repo
                        && d == &active.content_digest
                },
            )
    }) || composer_target.is_some();

    let has_any = banner["kind"] != "none"
        || composer_pending.is_some()
        || !inbox_pending.is_empty()
        || menu_project.is_some();
    if !has_any {
        return None;
    }

    let revision = digest((
        &banner,
        &composer_pending,
        &inbox_pending,
        &menu_project,
        direnv_installed,
        &menu_repos,
        has_review_slot,
    ));
    Some(json!({
        "revision": revision,
        "banner": banner,
        "composer_pending": composer_pending,
        "inbox_pending": inbox_pending,
        "menu_project": menu_project,
        "direnv_installed": direnv_installed,
        "menu_repos": menu_repos,
        "has_review_slot": has_review_slot,
    }))
}
