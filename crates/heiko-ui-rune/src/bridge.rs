//! Projects the toolkit-free workspace into Rune shell and transcript data.

use std::{collections::HashSet, time::Duration};

use heiko_agent::{
    event::{LimitKind, StopReason},
    tool::RunId as AgentRunId,
};
use heiko_ui_data::theme::{Accent, ToolKind};
use heiko_ui_plugin::{
    slots,
    title::{TitlePolicy, TitlePolicyChoice},
};
use heiko_ui_state::{
    attention::Attention,
    catalog::Catalog,
    models::Effort,
    pairing::PairStep,
    route::Route,
    setup::SetupStep,
    view::{Item, RunStatus as ViewRunStatus, RunView, ToolCard, ToolState},
    workspace::{
        WorkspaceEvent,
        headless::{HeadlessWorkspace, run_attention},
    },
};

use crate::state::{
    InboxItem,
    MAX_BACK_STACK,
    ModelEntry,
    PluginEntry,
    ProjectSummary,
    RepoEntry,
    ResolvedInboxItem,
    RunStatus,
    RunSummary,
    RuneShellState,
    ShellRoute,
    SpineStep,
    SpineStepState,
    TranscriptItem,
};

/// Returns the active default agent name from the catalog, falling back to `"coder"`.
pub(crate) fn default_agent(catalog: &Catalog) -> &str {
    if catalog.agent.is_empty() {
        "coder"
    } else {
        catalog.agent.as_str()
    }
}

/// The choices a plugin directory can show for a contested host slot.
pub(crate) struct PluginRole {
    pub slot: String,
    pub candidates: Vec<String>,
    pub preferred: String,
}

pub(crate) fn plugin_roles(ws: &HeadlessWorkspace) -> Vec<PluginRole> {
    ws.synced
        .catalog
        .slots
        .iter()
        .filter_map(|slot| {
            let mut seen = HashSet::new();
            let candidates: Vec<_> = slot
                .candidates
                .iter()
                .filter(|name| seen.insert(name.as_str()))
                .cloned()
                .collect();
            if candidates.len() < 2 {
                return None;
            }
            let pick = ws
                .synced
                .ui_state
                .get(slots::PICKS, &slot.name)
                .and_then(serde_json::Value::as_str);
            let preferred = slots::chosen(&candidates, pick)?.to_owned();
            Some(PluginRole {
                slot: slot.name.clone(),
                candidates,
                preferred,
            })
        })
        .collect()
}

/// A control can survive a catalog update between rendering and pressing.
pub(crate) fn choose_plugin_role(
    ws: &mut HeadlessWorkspace,
    slot: &str,
    candidate: &str,
    now: u64,
) -> Option<WorkspaceEvent> {
    let candidates = &ws
        .synced
        .catalog
        .slots
        .iter()
        .find(|item| item.name == slot)?
        .candidates;
    let value = serde_json::Value::String(candidate.to_owned());
    if !candidates.iter().any(|name| name == candidate)
        || !candidates.iter().any(|name| name != candidate)
        || ws.synced.ui_state.get(slots::PICKS, slot) == Some(&value)
    {
        return None;
    }
    Some(ws.set_plugin_ui(slots::PICKS, slot, Some(value), now))
}

pub(crate) fn luau_title_policy(ws: &HeadlessWorkspace) -> Option<TitlePolicy> {
    let overview = ws.synced.catalog.plugin_data.get("heiko-luau-plugins")?;
    serde_json::from_value(overview.json().get("title_policy")?.clone()).ok()
}

pub(crate) fn choose_luau_title_policy(
    ws: &HeadlessWorkspace,
    choice: &TitlePolicyChoice,
) -> Option<WorkspaceEvent> {
    let policy = luau_title_policy(ws)?;
    let changed = match choice {
        TitlePolicyChoice::Select { package } => {
            policy.candidates.contains(package)
                && policy.preferred.as_ref() != Some(package)
        }
        TitlePolicyChoice::Reset => policy.preferred.is_some(),
    };
    changed.then(|| WorkspaceEvent::PluginAct {
        plugin: "heiko-luau-plugins".to_owned(),
        action: serde_json::json!({ "act": "set_title_policy", "choice": choice }),
        asker: None,
        setup_scope: None,
        request: None,
    })
}

/// Projects a toolkit-free [`HeadlessWorkspace`] into [`RuneShellState`].
pub(crate) fn project_workspace_into_shell(
    workspace: &HeadlessWorkspace,
    shell: &mut RuneShellState,
) {
    let catalog = &workspace.synced.catalog;

    shell.route = project_route(workspace.route());
    let mut back_stack: Vec<ShellRoute> =
        workspace.back_stack().map(project_route).collect();
    if back_stack.len() > MAX_BACK_STACK {
        let excess = back_stack.len() - MAX_BACK_STACK;
        back_stack.drain(0..excess);
    }
    shell.back_stack = back_stack;
    shell.selected_project = workspace.project.as_ref().map(|p| p.0.clone());

    shell.projects = catalog
        .listed_projects()
        .map(|project| {
            let active_runs = workspace
                .synced
                .runs
                .iter()
                .filter(|run| {
                    !workspace.synced.closed.contains(&run.id)
                        && run.status.is_live()
                        && workspace.project_of(run) == project.id
                })
                .count();
            ProjectSummary {
                id: project.id.0.clone(),
                name: project.name.clone(),
                repo_count: catalog.repos_of(&project.id).len(),
                active_runs,
            }
        })
        .collect();

    shell.repositories = catalog
        .listed()
        .map(|repo| RepoEntry {
            id: repo.id.clone(),
            name: repo.name.clone(),
            branch: repo.trunk.clone().unwrap_or_else(|| "main".to_owned()),
            changed_files: repo.open_prs as usize,
        })
        .collect();

    if shell
        .repo_row_menu
        .as_ref()
        .is_some_and(|id| !shell.repositories.iter().any(|repo| &repo.id == id))
    {
        shell.repo_row_menu = None;
    }

    let default_choice = catalog.models.default_for(default_agent(catalog));
    let active_model = default_choice.model;
    shell.selected_effort = match default_choice.effort {
        Effort::Auto => Effort::Medium,
        effort => effort,
    };
    shell.selected_speed = default_choice.speed;
    shell.models = catalog
        .models
        .options
        .iter()
        .map(|option| {
            let provider = catalog.models.provider_label_for(&option.id);
            let provider = if provider.is_empty() {
                option.provider.clone()
            } else {
                provider.to_owned()
            };
            ModelEntry {
                id: option.id.clone(),
                name: option.label().to_owned(),
                provider,
                context_tokens: option.context,
                active: option.id == active_model,
                speeds: option.speeds.clone(),
            }
        })
        .collect();

    let luau_entries = luau_plugin_entries(catalog);
    let has_luau = !luau_entries.is_empty();
    let mut plugins: Vec<PluginEntry> = catalog
        .plugins
        .iter()
        .filter(|plugin| !(has_luau && plugin.name == "heiko-luau-plugins"))
        .map(|plugin| PluginEntry {
            name: plugin.name.clone(),
            summary: plugin.description.clone(),
            enabled: true,
            accent: plugin.accent,
            is_luau: false,
            status_note: plugin.note.as_ref().map(|n| n.text.clone()),
        })
        .collect();
    plugins.extend(luau_entries);
    shell.plugins = plugins;

    let mut inbox = Vec::new();
    shell.runs = workspace
        .synced
        .runs
        .iter()
        .map(|run| {
            let attention = run_attention(run);
            let unread = workspace.unread(run);
            let needs_attention = attention.needs_you() || unread > 0;
            let status = project_run_status(&run.status, &attention);
            let project_id = workspace.project_of(run).0;
            let (repository, branch) = run
                .repos
                .first()
                .and_then(|id| catalog.repo_by_id(id))
                .map(|repo| {
                    (
                        repo.name.clone(),
                        repo.trunk.clone().unwrap_or_else(|| "main".to_owned()),
                    )
                })
                .unwrap_or_else(|| {
                    let repo_name = if project_id.is_empty() {
                        "workspace".to_owned()
                    } else {
                        project_id.clone()
                    };
                    (repo_name, "main".to_owned())
                });

            let tokens_used = run.context.used.max(run.usage.tokens);
            let token_budget = run
                .context
                .window
                .or(run.limits.max_tokens)
                .unwrap_or(1_000_000);

            if workspace.run_in_inbox(run) {
                inbox.push(InboxItem {
                    id: format!("inbox-{}", run.id.0),
                    run_id: run.id.0.to_string(),
                    project_id: project_id.clone(),
                    title: run.title.clone(),
                    summary: attention_summary(&attention, unread),
                    status,
                });
            }

            RunSummary {
                id: run.id.0.to_string(),
                parent_id: run.origin.parent().map(|p| p.0.to_string()),
                project_id,
                title: run.title.clone(),
                status,
                needs_attention,
                model: run.model.clone(),
                repository,
                branch,
                tokens_used,
                token_budget,
            }
        })
        .collect();
    shell.inbox = inbox;
    shell.cancelling_runs.retain(|run_id| {
        workspace
            .synced
            .runs
            .iter()
            .any(|r| r.id.0.as_ref() == run_id && r.status.is_live())
    });
    shell.project_composer_from_workspace(
        workspace.composer_draft_key(),
        workspace.fields.composer.text(),
    );
}

/// Projects resolved (Done tab) inbox runs directly from [`HeadlessWorkspace`] on demand.
pub(crate) fn project_done_inbox_items(
    workspace: &HeadlessWorkspace,
) -> Vec<ResolvedInboxItem> {
    workspace
        .synced
        .runs
        .iter()
        .filter(|run| {
            !workspace.run_in_inbox(run) && workspace.run_in_inbox_done(run)
        })
        .map(|run| {
            let attention = run_attention(run);
            let status = project_run_status(&run.status, &attention);
            ResolvedInboxItem {
                id: format!("inbox-done-{}", run.id.0),
                project_id: workspace.project_of(run).0,
                run_id: Some(run.id.0.to_string()),
                title: run.title.clone(),
                summary: attention_summary(&attention, 0),
                resolution: status.label().to_owned(),
            }
        })
        .collect()
}

/// Projects a toolkit-free [`Route`] into a [`ShellRoute`].
pub fn project_route(route: &Route) -> ShellRoute {
    match route {
        Route::Inbox { .. } => ShellRoute::Inbox,
        Route::Issues { .. } => ShellRoute::Issues,
        Route::Issue { issue } => ShellRoute::Issue(issue.clone()),
        Route::Runs => ShellRoute::Runs,
        Route::More => ShellRoute::More,
        Route::NewRun => ShellRoute::NewRun,
        Route::Run(id) => ShellRoute::Run(id.0.to_string()),
        Route::Plan(id) => ShellRoute::Plan(id.0.to_string()),
        Route::PullRequest(id) => ShellRoute::PullRequest(id.0.to_string()),
        Route::Compare { main, fork } => ShellRoute::Compare {
            main: main.0.to_string(),
            fork: fork.0.to_string(),
        },
        Route::Plugin { plugin, page, .. } => ShellRoute::Plugin {
            plugin: plugin.clone(),
            page: page.clone(),
        },
        Route::History => ShellRoute::History,
        Route::Models => ShellRoute::Models,
        Route::Plugins => ShellRoute::Plugins,
        Route::Repositories => ShellRoute::Repositories,
        Route::Workspace => ShellRoute::Workspace,
        Route::Active => ShellRoute::Active,
        Route::Setup(_) => ShellRoute::Setup,
        Route::Pair(_) => ShellRoute::Pairing,
    }
}

/// Translates a [`ShellRoute`] back into a toolkit-free [`Route`].
pub fn shell_route_to_workspace(route: &ShellRoute) -> Route {
    match route {
        ShellRoute::Inbox => Route::inbox(),
        ShellRoute::Issues => Route::board(),
        ShellRoute::Issue(issue) => Route::issue(issue.clone()),
        ShellRoute::Runs => Route::Runs,
        ShellRoute::More => Route::More,
        ShellRoute::NewRun => Route::NewRun,
        ShellRoute::Run(id) => Route::Run(AgentRunId(id.as_str().into())),
        ShellRoute::Plan(id) => Route::Plan(AgentRunId(id.as_str().into())),
        ShellRoute::PullRequest(id) => {
            Route::PullRequest(AgentRunId(id.as_str().into()))
        }
        ShellRoute::Compare { main, fork } => Route::Compare {
            main: AgentRunId(main.as_str().into()),
            fork: AgentRunId(fork.as_str().into()),
        },
        ShellRoute::Plugin { plugin, page } => Route::Plugin {
            plugin: plugin.clone(),
            page: page.clone(),
            params: Default::default(),
        },
        ShellRoute::History => Route::History,
        ShellRoute::Models => Route::Models,
        ShellRoute::Plugins => Route::Plugins,
        ShellRoute::Repositories => Route::Repositories,
        ShellRoute::Workspace => Route::Workspace,
        ShellRoute::Active => Route::Active,
        ShellRoute::Setup => Route::Setup(SetupStep::Welcome),
        ShellRoute::Pairing => Route::Pair(PairStep::Welcome),
    }
}

fn luau_plugin_entries(catalog: &Catalog) -> Vec<PluginEntry> {
    if let Some(overview) = catalog.plugin_data.get("heiko-luau-plugins")
        && let Some(entries) =
            overview.json().get("plugins").and_then(|v| v.as_array())
        && !entries.is_empty()
    {
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            let Some(name) = entry
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let description = entry
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_owned();
            let standing = entry
                .get("standing")
                .and_then(|s| s.get("state"))
                .and_then(|s| s.as_str())
                .unwrap_or("active");
            let enabled = standing != "disabled";
            let status_note = match standing {
                "waiting" => Some("waiting for you".to_owned()),
                "failing" => Some("tests failing".to_owned()),
                "broken" => Some("does not load".to_owned()),
                _ => None,
            };
            let accent: Option<Accent> = entry
                .get("declaration")
                .and_then(|d| d.get("accent"))
                .and_then(|a| serde_json::from_value(a.clone()).ok());
            out.push(PluginEntry {
                name: name.to_owned(),
                summary: description,
                enabled,
                accent,
                is_luau: true,
                status_note,
            });
        }
        return out;
    }

    catalog
        .plugins
        .iter()
        .find(|p| p.name == "heiko-luau-plugins")
        .map(|host| {
            host.entries
                .iter()
                .map(|entry| {
                    let is_disabled = entry
                        .note
                        .as_ref()
                        .is_some_and(|n| n.text == "disabled");
                    let status_note = entry
                        .note
                        .as_ref()
                        .filter(|n| n.text != "disabled")
                        .map(|n| n.text.clone());
                    PluginEntry {
                        name: entry.name.clone(),
                        summary: entry.description.clone(),
                        enabled: !is_disabled,
                        accent: entry.accent,
                        is_luau: true,
                        status_note,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn project_run_status(
    status: &ViewRunStatus,
    attention: &Attention,
) -> RunStatus {
    if matches!(
        attention,
        Attention::Asks { .. }
            | Attention::WouldConflict { .. }
            | Attention::ReadyToLand { .. }
            | Attention::ConflictsOnMain { .. }
            | Attention::Queued(_)
    ) {
        return RunStatus::Waiting;
    }
    match status {
        ViewRunStatus::Planning | ViewRunStatus::Running => RunStatus::Running,
        ViewRunStatus::Interrupted => RunStatus::Stopped,
        ViewRunStatus::Finished(StopReason::Stop) => RunStatus::Done,
        ViewRunStatus::Finished(StopReason::Error(_)) => RunStatus::Failed,
        ViewRunStatus::Finished(
            StopReason::Cancelled | StopReason::Limit(_),
        ) => RunStatus::Stopped,
    }
}

fn attention_summary(attention: &Attention, unread: usize) -> String {
    match attention {
        Attention::Asks { question } => question.clone(),
        Attention::ReadyToLand { changes } => {
            format!(
                "Ready to land ({}).",
                heiko_ui_state::attention::count(*changes, "change")
            )
        }
        Attention::WouldConflict { files } => {
            format!(
                "Landing would conflict in {}.",
                heiko_ui_state::attention::count(files.len(), "file")
            )
        }
        Attention::ConflictsOnMain { files } => {
            format!(
                "Conflicts on main in {}.",
                heiko_ui_state::attention::count(files.len(), "file")
            )
        }
        Attention::Queued(queued) => {
            format!("Queued at #{} to land.", queued.position)
        }
        Attention::Failed => "Run stopped with an error.".to_owned(),
        Attention::Interrupted => "Run was interrupted.".to_owned(),
        Attention::Working { turn } => {
            if unread > 0 {
                format!(
                    "{} unread while working (turn {turn}).",
                    heiko_ui_state::attention::count(unread, "reply")
                )
            } else {
                format!("Working on turn {turn}.")
            }
        }
        Attention::Landed => "Landed.".to_owned(),
        Attention::Dropped => "Dropped.".to_owned(),
        Attention::Idle => {
            if unread > 0 {
                format!(
                    "{} unread.",
                    heiko_ui_state::attention::count(unread, "reply")
                )
            } else {
                "Waiting for your next message.".to_owned()
            }
        }
    }
}

/// Formats an automatic retry delay into a compact human-readable duration.
pub fn format_retry_delay(delay: Duration) -> String {
    let secs = delay.as_secs();
    if secs >= 60 {
        let mins = secs / 60;
        let rem = secs % 60;
        if rem == 0 {
            format!("{mins}m")
        } else {
            format!("{mins}m {rem}s")
        }
    } else if secs > 0 {
        format!("{secs}s")
    } else {
        format!("{}ms", delay.as_millis())
    }
}

/// Formats the headline for an automatic retry event.
pub fn format_retry_label(attempt: u32, delay: Duration) -> String {
    format!(
        "Retrying (attempt {attempt}) in {}",
        format_retry_delay(delay)
    )
}

/// Formats a terminal [`StopReason`] into `(headline, detail, is_error)` when it
/// should be surfaced in the transcript or inspector.
pub fn format_stop_notice(
    stop: &StopReason,
) -> Option<(String, Option<String>, bool)> {
    match stop {
        StopReason::Stop => None,
        StopReason::Error(err) => Some((
            "Run failed".to_owned(),
            (!err.trim().is_empty()).then(|| err.clone()),
            true,
        )),
        StopReason::Limit(LimitKind::Turns) => Some((
            "Turn limit reached".to_owned(),
            Some("Send a follow-up message to continue.".to_owned()),
            false,
        )),
        StopReason::Limit(LimitKind::Tokens) => Some((
            "Token limit reached".to_owned(),
            Some(
                "Start a new run or send a follow-up message to continue."
                    .to_owned(),
            ),
            false,
        )),
        StopReason::Limit(LimitKind::Time) => Some((
            "Time limit reached".to_owned(),
            Some("Send a follow-up message to continue.".to_owned()),
            false,
        )),
        StopReason::Cancelled => Some((
            "Run stopped".to_owned(),
            Some("Send a message to continue.".to_owned()),
            false,
        )),
    }
}

/// Resolves display names for a run's own repository membership against the
/// catalog without falling back to unrelated catalog repositories.
pub fn resolve_run_repository_names(
    repo_ids: &[heiko_ui_plugin::RepoId],
    catalog_repos: &[heiko_ui_state::catalog::Repo],
) -> Vec<String> {
    repo_ids
        .iter()
        .map(|id| {
            catalog_repos
                .iter()
                .find(|r| r.id == *id)
                .map(|r| r.name.as_str())
                .filter(|name| !name.is_empty())
                .unwrap_or(id.0.as_str())
                .to_owned()
        })
        .collect()
}

pub(crate) fn project_run_transcript(
    workspace: &HeadlessWorkspace,
    run_id: &str,
) -> Option<Vec<TranscriptItem>> {
    let run = workspace
        .synced
        .runs
        .iter()
        .find(|run| run.id.0.as_ref() == run_id)?;
    let person = if workspace.synced.catalog.person.trim().is_empty() {
        "you"
    } else {
        workspace.synced.catalog.person.as_str()
    };
    Some(project_transcript(run, person))
}

fn project_transcript(run: &RunView, person: &str) -> Vec<TranscriptItem> {
    let mut out = Vec::with_capacity(run.items.len());
    let mut step_index = 0usize;
    let agent_name = if run.agent.is_empty() {
        "heiko".to_owned()
    } else {
        run.agent.clone()
    };

    for (idx, item) in run.items.iter().enumerate() {
        match item {
            Item::User(body) => out.push(TranscriptItem::User {
                id: format!("u-{idx}"),
                author: person.to_owned(),
                body: body.clone(),
            }),
            Item::Heiko(body) => out.push(TranscriptItem::Assistant {
                id: format!("h-{idx}"),
                agent: "heiko".to_owned(),
                body: body.clone(),
            }),
            Item::Text(body) => out.push(TranscriptItem::Assistant {
                id: format!("a-{idx}"),
                agent: agent_name.clone(),
                body: body.clone(),
            }),
            Item::Tool(card) => {
                step_index += 1;
                out.push(TranscriptItem::Step {
                    id: card.call_id.clone(),
                    step: project_tool_card(step_index, card),
                });
            }
            Item::Plugin(note) => out.push(TranscriptItem::Assistant {
                id: format!("p-{idx}"),
                agent: note.plugin.clone(),
                body: note.text.clone(),
            }),
            Item::Retry {
                attempt,
                delay,
                error,
            } => out.push(TranscriptItem::Notice {
                id: format!("retry-{idx}"),
                label: format_retry_label(*attempt, *delay),
                detail: (!error.trim().is_empty()).then(|| error.clone()),
                is_error: false,
            }),
            Item::Stop { stop, .. } => {
                if let Some((label, detail, is_error)) =
                    format_stop_notice(stop)
                {
                    out.push(TranscriptItem::Notice {
                        id: format!("stop-{idx}"),
                        label,
                        detail,
                        is_error,
                    });
                }
            }
            Item::Pictures(_)
            | Item::Thinking { .. }
            | Item::Anchor { .. }
            | Item::Landed(_)
            | Item::ForkReady { .. }
            | Item::Rewrite { .. }
            | Item::TurnEnd { .. } => {}
        }
    }
    out
}

pub(crate) fn project_tool_card(index: usize, card: &ToolCard) -> SpineStep {
    let kind = ToolKind::of(&card.tool).unwrap_or(ToolKind::Run);
    let (receipt, state) = match &card.state {
        ToolState::Running => (String::new(), SpineStepState::Running),
        ToolState::Done { summary } => {
            (summary.clone().unwrap_or_default(), SpineStepState::Done)
        }
        ToolState::Failed(error) => (error.clone(), SpineStepState::Failed),
        ToolState::Blocked { reason, .. } => {
            (reason.clone(), SpineStepState::Refused)
        }
        ToolState::Flagged { plugin } => {
            (format!("flagged by {plugin}"), SpineStepState::WaitsOnYou)
        }
    };
    SpineStep {
        index,
        kind,
        verb: card.tool.clone(),
        subject: card.summary.clone(),
        receipt,
        state,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hegel::{TestCase, generators as gs};
    use heiko_crdt::dot::ReplicaId;
    use heiko_ui_state::update::HostUpdate;
    use serde_json::json;

    use super::*;

    fn test_replica() -> ReplicaId {
        ReplicaId::from_bytes([7u8; 16])
    }

    #[hegel::test(test_cases = 24)]
    fn plugin_role_choices_survive_class_a_and_reject_stale_clicks(
        tc: TestCase,
    ) {
        use heiko_ui_plugin::slots::{Fills, Slot};
        use heiko_ui_state::{catalog::SlotInfo, workspace::ClassAStamp};

        const SLOT: Slot<()> = Slot::new("heiko.provider");
        let orders = vec![
            vec![],
            vec!["alpha"],
            vec!["alpha", "alpha"],
            vec!["alpha", "beta"],
            vec!["beta", "alpha"],
            vec!["gamma", "alpha", "beta"],
            vec!["gamma", "alpha"],
        ];
        let removed = tc.draw(gs::sampled_from(orders));
        let clicked = tc.draw(gs::sampled_from(vec!["alpha", "beta", "gamma"]));
        let mut workspace = HeadlessWorkspace::new(test_replica());
        let mut peer = HeadlessWorkspace::new(ReplicaId::from_bytes([8; 16]));
        let publish = |ws: &mut HeadlessWorkspace, names: &[&str]| {
            ws.apply(
                &HostUpdate::Catalog(Box::new(Catalog {
                    slots: vec![SlotInfo {
                        name: SLOT.name().into(),
                        candidates: names
                            .iter()
                            .map(|name| (*name).into())
                            .collect(),
                    }],
                    ..Catalog::default()
                })),
                1,
            );
        };
        publish(&mut workspace, &["alpha", "beta", "gamma"]);
        // Capture the candidate the control represented before catalog refresh.
        let captured = plugin_roles(&workspace)[0]
            .candidates
            .iter()
            .find(|name| *name == clicked)
            .unwrap()
            .clone();
        publish(&mut workspace, &removed);
        publish(&mut peer, &removed);
        let mut distinct = Vec::new();
        for name in &removed {
            if !distinct.contains(name) {
                distinct.push(*name);
            }
        }
        let approved = distinct.len() > 1 && distinct.contains(&clicked);
        let output =
            choose_plugin_role(&mut workspace, SLOT.name(), &captured, 2);
        assert_eq!(output.is_some(), approved);
        if let Some(WorkspaceEvent::Ui {
            event,
            class_a:
                Some(ClassAStamp {
                    delta: Some(delta), ..
                }),
        }) = output
        {
            assert_eq!(event.plugin, slots::PICKS);
            assert_eq!(event.key, SLOT.name());
            assert_eq!(event.value, Some(json!(clicked)));
            peer.apply(&HostUpdate::ClassADelta(delta), 3);
            assert!(
                choose_plugin_role(&mut workspace, SLOT.name(), &captured, 4)
                    .is_none()
            );
        } else {
            assert!(!approved);
        }
        let mut priority = distinct;
        if approved {
            priority.retain(|name| *name != clicked);
            priority.insert(0, clicked);
        }
        for replica in [&workspace, &peer] {
            let mut fills = Fills::default();
            fills.declare(SLOT.name(), &removed);
            for name in &removed {
                fills.filling(name, &[SLOT.name().into()]);
                fills.fill(&SLOT, Arc::new(()));
            }
            fills.picks_from(&replica.synced.ui_state);
            let actual: Vec<_> =
                fills.all(&SLOT).into_iter().map(|(name, _)| name).collect();
            assert_eq!(actual, priority);
            let roles = plugin_roles(replica);
            assert_eq!(roles.len(), usize::from(priority.len() > 1));
            if let Some(role) = roles.first() {
                assert_eq!(role.preferred, priority[0]);
            }
        }
    }

    #[test]
    fn project_route_and_shell_route_to_workspace_preserve_distinct_screens() {
        let shell_routes = [
            ShellRoute::Inbox,
            ShellRoute::Issues,
            ShellRoute::Issue("is-3f2a".into()),
            ShellRoute::Runs,
            ShellRoute::More,
            ShellRoute::NewRun,
            ShellRoute::Run("retry-after".into()),
            ShellRoute::Plan("retry-after".into()),
            ShellRoute::PullRequest("retry-after".into()),
            ShellRoute::Compare {
                main: "retry-after".into(),
                fork: "backoff".into(),
            },
            ShellRoute::Plugin {
                plugin: "heiko-memory".into(),
                page: "notes".into(),
            },
            ShellRoute::History,
            ShellRoute::Models,
            ShellRoute::Plugins,
            ShellRoute::Repositories,
            ShellRoute::Workspace,
            ShellRoute::Active,
            ShellRoute::Setup,
            ShellRoute::Pairing,
        ];
        for sr in &shell_routes {
            let ws_route = shell_route_to_workspace(sr);
            assert_eq!(&project_route(&ws_route), sr);
            if *sr != ShellRoute::Inbox {
                assert_ne!(
                    project_route(&ws_route),
                    ShellRoute::Inbox,
                    "{ws_route:?} must not collapse onto ShellRoute::Inbox"
                );
            }
        }
    }
}
