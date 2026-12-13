//! Projects the Agents overview screen and resolves its exact actions (issue #360).

use std::{collections::BTreeMap, sync::Arc};

use heiko_agent::tool::RunId;
use heiko_ui_client::agents_overview::{
    ALLOWANCE_BARS,
    Action,
    AgentRow,
    Binding,
    MAX_AGENTS,
    NEEDS_YOU_SLOT,
    StatusKind,
    View,
    WakeItem,
};
use heiko_ui_plugin::{
    ProjectId,
    tree::{ButtonSize, Kind, Node, State, draft_key},
};
use heiko_ui_state::{
    plugins::Origin,
    route::Route,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::{El, col};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    ContentFrame,
    canonical_digest as digest,
    display_capped as display,
    scoped_plugin::{Mounted, Scope},
};
use crate::{RuneShellState, plugins};

const PLUGIN: &str = "heiko-agents";
const PAGE: &str = "agents";
const NEW_PAGE: &str = "new-agent";
const ALLOW_MORE_LABEL: &str = "Allow as much again today";
const NEEDS_YOU_WIDTHS: [f32; 4] = [1.6, 1.0, 6.0, 2.4];

pub(super) const SLOT: &str = NEEDS_YOU_SLOT;
pub(super) const FETCH_PREFIX: &str = "heiko-agents-needs-you/";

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
    purpose: String,
    status: StatusData,
    #[serde(default)]
    triggers: Vec<TriggerData>,
    #[serde(default)]
    used_today: u64,
    #[serde(default)]
    cap_today: u64,
    #[serde(default)]
    queued: usize,
    #[serde(default)]
    last: Option<LastData>,
    #[serde(default)]
    chat: Option<String>,
    #[serde(default)]
    sandbox: Option<String>,
    #[serde(default)]
    notices: Vec<NoticeData>,
    #[serde(default)]
    scheduled: Vec<ScheduledData>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum StatusData {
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
struct TriggerData {
    kind: TriggerKindData,
    #[serde(default)]
    next: Option<i64>,
    #[serde(default)]
    error: Option<String>,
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
    #[serde(default)]
    next: i64,
}

#[derive(Debug, Deserialize)]
struct LastData {
    at: i64,
    line: String,
}

#[derive(Debug, Deserialize)]
struct NoticeData {
    id: String,
    at: i64,
    text: String,
    #[serde(default)]
    choices: Option<Vec<String>>,
}

fn is_overview_route(route: &Route) -> bool {
    matches!(
        route,
        Route::Plugin { plugin, page, params }
            if plugin == PLUGIN && page == PAGE && !params.contains_key("section")
    )
}

fn read_overview(workspace: &HeadlessWorkspace) -> OverviewData {
    workspace
        .synced
        .catalog
        .plugin_data
        .get(PLUGIN)
        .and_then(|value| serde_json::from_value(value.json().clone()).ok())
        .unwrap_or_default()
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

fn events_label(count: usize) -> String {
    match count {
        0 => "no events".to_owned(),
        n => heiko_ui_data::format::counted(n, "event"),
    }
}

fn waits_on_you(agent: &AgentData) -> usize {
    let state_wait =
        matches!(agent.status, StatusData::AtCap | StatusData::Broken { .. });
    agent.notices.len() + usize::from(state_wait)
}

fn used_share(agent: &AgentData) -> f32 {
    if agent.cap_today == 0 {
        return 1.0;
    }
    (agent.used_today as f64 / agent.cap_today as f64).min(1.0) as f32
}

fn next_wake(agent: &AgentData) -> Option<i64> {
    agent
        .triggers
        .iter()
        .filter_map(|trigger| trigger.next)
        .chain(agent.scheduled.iter().map(|scheduled| scheduled.next))
        .min()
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

fn live_chat_run(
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    name: String,
    revision: String,
    project_id: Option<String>,
    chat_run_id: Option<String>,
    can_allow_more: bool,
}

#[derive(PartialEq)]
pub(super) struct AgentsOverview {
    pub(super) view: View,
    targets: BTreeMap<String, Target>,
}

impl AgentsOverview {
    pub(super) fn capture(
        _state: &RuneShellState,
        workspace: &HeadlessWorkspace,
    ) -> Option<Self> {
        if !is_overview_route(workspace.route()) {
            return None;
        }
        let overview = read_overview(workspace);
        let mut rows =
            Vec::with_capacity(overview.agents.len().min(MAX_AGENTS));
        let mut targets = BTreeMap::new();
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
            let status = status_kind(&agent.status);
            let can_allow_more = status == StatusKind::AtCap;
            waits = waits.saturating_add(waits_on_you(agent));

            let id = digest((project_id.as_deref(), agent.name.as_str()));
            if targets.contains_key(&id) {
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
                (StatusData::Waiting, None)
                | (StatusData::Broken { .. }, _) => None,
            };

            let wakes = agent
                .triggers
                .iter()
                .take(8)
                .map(|trigger| WakeItem {
                    kind: trigger_kind_label(&trigger.kind).to_owned(),
                    label: display(&trigger_label(&trigger.kind), 120),
                    error: trigger.error.is_some(),
                })
                .collect();

            let share = used_share(agent);
            let lit = (share * ALLOWANCE_BARS as f32).round() as u32;
            let allowance_lit = if share > 0.0 { lit.max(1) } else { 0 };

            let (last_line, last_at_ms) = match &agent.last {
                Some(last) => (
                    Some(display(&last.line, 160)),
                    Some(last.at.saturating_mul(1000)),
                ),
                None => (None, None),
            };

            targets.insert(
                id.clone(),
                Target {
                    name: agent.name.clone(),
                    revision: revision.clone(),
                    project_id: project_id.clone(),
                    chat_run_id: chat_run_id.clone(),
                    can_allow_more,
                },
            );

            rows.push(AgentRow {
                id,
                revision,
                name: display(&agent.name, 80),
                purpose: display(&agent.purpose, 240),
                status,
                status_label: status_label(&agent.status).to_owned(),
                caption,
                sandbox_warning: agent
                    .sandbox
                    .as_deref()
                    .map(|warning| display(warning, 200)),
                wakes,
                last_line,
                last_at_ms,
                allowance_percent: format!("{:.0}%", share * 100.0),
                allowance_lit,
                allowance_total: ALLOWANCE_BARS,
                allowance_hot: can_allow_more,
                project_id,
                chat_run_id,
                has_chat,
                can_allow_more,
            });
        }

        let total = rows.len();
        let revision = digest((
            total,
            waits,
            rows.iter()
                .map(|row| (&row.id, &row.revision))
                .collect::<Vec<_>>(),
        ));

        Some(Self {
            view: View {
                revision,
                total,
                waits,
                can_create: true,
                has_needs_you: waits > 0,
                rows,
            },
            targets,
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(&self, state: &mut RuneShellState, binding: &Binding) {
        if !self.admits(binding) {
            return;
        }
        match &binding.action {
            Action::OpenChat { id } => {
                let Some(target) = self.targets.get(id) else {
                    return;
                };
                if target.revision != binding.revision {
                    return;
                }
                let (Some(project_id), Some(chat_run_id)) =
                    (&target.project_id, &target.chat_run_id)
                else {
                    return;
                };
                let live_ok = state.with_workspace(|ws| {
                    find_agent_project(ws, &target.name).as_deref()
                        == Some(project_id.as_str())
                        && live_chat_run(
                            ws,
                            Some(project_id.as_str()),
                            Some(chat_run_id.as_str()),
                        )
                        .as_deref()
                            == Some(chat_run_id.as_str())
                });
                if !live_ok {
                    return;
                }
                let project = ProjectId::from(project_id.as_str());
                let run_id = RunId(chat_run_id.clone().into());
                state.update_workspace(|ws| {
                    ws.project = Some(project.clone());
                    ws.switcher_open = false;
                    ws.open_projects.insert(project);
                    let events = ws.navigate(Route::Run(run_id));
                    ((), events)
                });
            }
            Action::OpenProject { id } => {
                let Some(target) = self.targets.get(id) else {
                    return;
                };
                if target.revision != binding.revision {
                    return;
                }
                let Some(project_id) = &target.project_id else {
                    return;
                };
                let live_ok = state.with_workspace(|ws| {
                    find_agent_project(ws, &target.name).as_deref()
                        == Some(project_id.as_str())
                });
                if !live_ok {
                    return;
                }
                state.select_workspace_project(&ProjectId::from(
                    project_id.as_str(),
                ));
            }
            Action::NewAgent {} => {
                if self.view.revision != binding.revision
                    || !self.view.can_create
                {
                    return;
                }
                state.navigate_workspace(Route::Plugin {
                    plugin: PLUGIN.to_owned(),
                    page: NEW_PAGE.to_owned(),
                    params: Default::default(),
                });
            }
            Action::AllowMore { id } => {
                let Some(target) = self.targets.get(id) else {
                    return;
                };
                if target.revision != binding.revision || !target.can_allow_more
                {
                    return;
                }
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: PLUGIN.to_owned(),
                        action: json!({
                            "act": "allow_more",
                            "agent": target.name,
                        }),
                        asker: None,
                        setup_scope: None,
                        request: None,
                    },
                );
            }
        }
    }
}

#[derive(PartialEq)]
pub(super) struct NeedsYou {
    scope: Scope,
    tree: Arc<Node>,
}

impl NeedsYou {
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
    ) -> Option<Self> {
        if !is_overview_route(workspace.route()) {
            return None;
        }
        let overview = read_overview(workspace);
        let waiting: Vec<&AgentData> = overview
            .agents
            .iter()
            .filter(|agent| waits_on_you(agent) > 0)
            .collect();
        if waiting.is_empty() {
            return None;
        }
        let waits: usize =
            waiting.iter().map(|agent| waits_on_you(agent)).sum();
        let compact = state.is_compact();
        let mut ui_snapshot = workspace.synced.ui_state.of(PLUGIN).clone();
        if let Some(local) = state.local_plugin_ui.get(PLUGIN) {
            ui_snapshot.extend(local.clone());
        }
        let draft = |key: &str| {
            ui_snapshot
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let tree = build_needs_you_tree(&waiting, waits, compact, &draft);
        let project = workspace
            .active_project_id()
            .map(|id| id.as_str().to_owned());
        Some(Self {
            scope: Scope::new(
                state,
                workspace.route().clone(),
                project.as_deref(),
            ),
            tree: Arc::new(tree),
        })
    }

    pub(super) fn mount(
        &self,
        state: &RuneShellState,
        installation: u64,
    ) -> Option<Mounted> {
        Mounted::new(
            state,
            self.scope.clone(),
            PLUGIN,
            installation,
            FETCH_PREFIX,
        )
    }

    pub(super) fn matches(&self, mounted: &Mounted) -> bool {
        mounted.matches(&self.scope, PLUGIN)
    }

    pub(super) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        mounted: Option<&Mounted>,
    ) -> Option<El> {
        let mounted = mounted?;
        let width = (frame.viewport.0 - 48.0).max(240.0);
        let body = plugins::plugin_tree_scoped(
            state,
            PLUGIN,
            mounted.key(),
            &self.tree,
            Origin::default(),
            width,
            Some(frame.mount_modal),
            mounted.tree_scope(),
        );
        Some(
            col()
                .key("agents-needs-you-child")
                .w_full()
                .min_w(0.0)
                .child(body),
        )
    }
}

fn state_mark(status: &StatusData) -> Node {
    let state = match status {
        StatusData::Working => State::Working,
        StatusData::Waiting => State::Idle,
        StatusData::Paused => State::Held,
        StatusData::AtCap | StatusData::Broken { .. } => State::Stopped,
    };
    Node::status(state, status_label(status))
}

fn small_act_button(label: &str, kind: Kind, action: Value) -> Node {
    Node::button(label, kind, ButtonSize::Small, "act", action)
}

fn answer_input(agent: &str, notice: &str) -> String {
    format!("agent-answer-{agent}-{notice}")
}

fn build_needs_you_tree(
    agents: &[&AgentData],
    waits: usize,
    compact: bool,
    draft: &dyn Fn(&str) -> Option<String>,
) -> Node {
    let head = Node::Header {
        title: "Needs you".into(),
        meta: vec![Node::Badge {
            text: waits.to_string(),
            hot: true,
        }],
        actions: vec![],
    };

    let own = |agent: &AgentData| match &agent.status {
        StatusData::AtCap => Some((
            format!(
                "Reached today's allowance; {} waiting.",
                events_label(agent.queued),
            ),
            Some(small_act_button(
                ALLOW_MORE_LABEL,
                Kind::Primary,
                json!({ "act": "allow_more", "agent": agent.name }),
            )),
        )),
        StatusData::Broken { error } => {
            Some((format!("Nothing wakes it: {error}"), None))
        }
        _ => None,
    };

    if compact {
        let mut rows = Vec::new();
        for agent in agents {
            if let Some((text, action)) = own(agent) {
                let mut row = vec![
                    state_mark(&agent.status),
                    Node::rich(format!("**{}**", agent.name)),
                    Node::text(text),
                    Node::Spacer,
                ];
                row.extend(action);
                rows.push(Node::Row { children: row });
            }
            for notice in &agent.notices {
                rows.push(notice_compact_row(agent, notice, draft));
            }
        }
        let mut section = vec![head];
        section.extend(Node::ruled(rows));
        return Node::Stack { children: section };
    }

    let mut rows = Vec::new();
    for agent in agents {
        if let Some((text, action)) = own(agent) {
            let mut end = vec![Node::Spacer];
            end.extend(action);
            rows.push(vec![
                Node::row([
                    state_mark(&agent.status),
                    Node::rich(format!("**{}**", agent.name)),
                ]),
                Node::Stack { children: vec![] },
                Node::text(text),
                Node::Row { children: end },
            ]);
        }
        for notice in &agent.notices {
            rows.push(notice_table_row(agent, notice, draft));
        }
    }
    Node::Stack {
        children: vec![
            head,
            Node::Table {
                head: vec![],
                rows,
                widths: NEEDS_YOU_WIDTHS.to_vec(),
            },
        ],
    }
}

fn notice_actions(
    agent: &AgentData,
    notice: &NoticeData,
    draft: &dyn Fn(&str) -> Option<String>,
) -> (Vec<Node>, Option<Node>) {
    match &notice.choices {
        None => (
            vec![small_act_button(
                "Dismiss",
                Kind::Ghost,
                json!({
                    "act": "dismiss",
                    "agent": agent.name,
                    "notice": notice.id,
                }),
            )],
            None,
        ),
        Some(choices) if !choices.is_empty() => (
            choices
                .iter()
                .enumerate()
                .map(|(index, choice)| {
                    small_act_button(
                        choice,
                        if index == 0 {
                            Kind::Primary
                        } else {
                            Kind::Plain
                        },
                        json!({
                            "act": "answer",
                            "agent": agent.name,
                            "notice": notice.id,
                            "answer": choice,
                        }),
                    )
                })
                .collect(),
            None,
        ),
        Some(_) => {
            let input = answer_input(&agent.name, &notice.id);
            let answer = draft(&draft_key(&input)).unwrap_or_default();
            let mut row = vec![Node::Input {
                id: input,
                placeholder: Some("Your answer".into()),
                multiline: false,
                submit: Some(format!("answer:{}/{}", agent.name, notice.id)),
                keep: false,
                secret: false,
                local: false,
                focus: None,
            }];
            if !answer.trim().is_empty() {
                row.push(Node::primary_button(
                    "Answer",
                    ButtonSize::Small,
                    "answer",
                    json!({
                        "agent": agent.name,
                        "notice": notice.id,
                        "answer": answer,
                    }),
                ));
            }
            (Vec::new(), Some(Node::Row { children: row }))
        }
    }
}

fn notice_compact_row(
    agent: &AgentData,
    notice: &NoticeData,
    draft: &dyn Fn(&str) -> Option<String>,
) -> Node {
    let (actions, field) = notice_actions(agent, notice, draft);
    let asks = notice.choices.is_some();
    let mark = if asks {
        Node::status(State::Ask, "asks")
    } else {
        Node::status(State::Idle, "says")
    };
    let mut head = vec![
        mark,
        Node::rich(format!("**{}**", agent.name)),
        Node::Ago {
            id: format!("notice-{}-{}", agent.name, notice.id),
            at: notice.at.saturating_mul(1000),
        },
    ];
    let under = if !asks {
        head.push(Node::Spacer);
        head.extend(actions);
        Vec::new()
    } else {
        actions
    };
    let mut stack =
        vec![Node::Row { children: head }, Node::text(&*notice.text)];
    if !under.is_empty() {
        stack.push(Node::Row { children: under });
    }
    stack.extend(field);
    Node::Stack { children: stack }
}

fn notice_table_row(
    agent: &AgentData,
    notice: &NoticeData,
    draft: &dyn Fn(&str) -> Option<String>,
) -> Vec<Node> {
    let (actions, field) = notice_actions(agent, notice, draft);
    let mark = if notice.choices.is_some() {
        Node::status(State::Ask, "asks")
    } else {
        Node::status(State::Idle, "says")
    };
    let mut said = vec![Node::text(&*notice.text)];
    said.extend(field);
    let mut end = vec![Node::Spacer];
    end.extend(actions);
    vec![
        Node::row([mark, Node::rich(format!("**{}**", agent.name))]),
        Node::Row {
            children: vec![Node::Ago {
                id: format!("notice-{}-{}", agent.name, notice.id),
                at: notice.at.saturating_mul(1000),
            }],
        },
        Node::Stack { children: said },
        Node::Row { children: end },
    ]
}
