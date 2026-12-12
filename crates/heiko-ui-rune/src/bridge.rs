//! Live bridge connecting [`HeadlessWorkspace`] (`heiko-ui-state`),
//! [`heiko_ui_tree_rune::Draw`], and `remote::drive` channels to
//! [`RuneShellState`] for the Rune frontend (ADR 0028, ADR 0045, ADR 0075).

use std::{collections::HashSet, time::Duration};

use heiko_agent::{
    event::{LimitKind, RunEvent, StopReason},
    tool::RunId as AgentRunId,
};
use heiko_crdt::dot::ReplicaId;
use heiko_ui_data::theme::{Accent, Palette, ToolKind};
use heiko_ui_plugin::{
    ProjectId,
    slots,
    title::{TitlePolicy, TitlePolicyChoice},
    tree::Node,
};
use heiko_ui_state::{
    attention::Attention,
    catalog::Catalog,
    models::{Effort, ModelChoice},
    pairing::PairStep,
    remote::{RemoteChannels, RemoteOut},
    route::Route,
    setup::SetupStep,
    update::HostUpdate,
    view::{Item, RunStatus as ViewRunStatus, RunView, ToolCard, ToolState},
    workspace::{
        AppliedEvent,
        ReplicaOutcome,
        WorkspaceEvent,
        headless::{HeadlessWorkspace, TextFieldState, run_attention},
    },
};
use heiko_ui_tree_rune::{Draw, OnAct};
use rune::El;

use crate::state::{
    InboxItem,
    MAX_BACK_STACK,
    ModelEntry,
    PluginEntry,
    ProjectSummary,
    RepoEntry,
    RunStatus,
    RunSummary,
    RuneShellState,
    ShellAction,
    ShellCommand,
    ShellRoute,
    SpineStep,
    SpineStepState,
    TranscriptItem,
};

/// Live bridge between toolkit-free [`HeadlessWorkspace`] state,
/// `remote::drive` channels, plugin [`Node`] rendering, and [`RuneShellState`].
pub struct RuneAppBridge {
    /// Authoritative toolkit-free workspace state (`heiko-ui-state`).
    pub workspace: HeadlessWorkspace,
    /// Projected Rune shell view state rendered by [`crate::shell::view`].
    pub shell: RuneShellState,
    remote: Option<RemoteChannels>,
    alerts: Vec<(String, String)>,
    needs_replica_persist: bool,
}

impl RuneAppBridge {
    /// Creates a new bridge with an empty [`HeadlessWorkspace`] stamped by
    /// `replica` and a [`RuneShellState`] sized for `viewport_width`.
    pub fn new(replica: ReplicaId, viewport_width: f32) -> Self {
        Self::with_workspace(HeadlessWorkspace::new(replica), viewport_width)
    }

    /// Creates a bridge around an existing [`HeadlessWorkspace`].
    pub fn with_workspace(
        workspace: HeadlessWorkspace,
        viewport_width: f32,
    ) -> Self {
        let mut bridge = Self {
            workspace,
            shell: RuneShellState::new(viewport_width),
            remote: None,
            alerts: Vec::new(),
            needs_replica_persist: false,
        };
        bridge.sync_shell();
        bridge
    }

    /// Alerts received from [`HostUpdate::Alert`] or [`RemoteOut::Alert`].
    pub fn alerts(&self) -> &[(String, String)] {
        &self.alerts
    }

    /// Drains accumulated alerts.
    pub fn take_alerts(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.alerts)
    }

    /// Whether the remote driver requested persisting a `replica.cbor` snapshot.
    pub fn take_needs_replica_persist(&mut self) -> bool {
        std::mem::take(&mut self.needs_replica_persist)
    }

    /// Applies one [`HostUpdate`] to [`HeadlessWorkspace`] at `now_nanos`,
    /// projects the updated live state into [`RuneShellState`], and returns
    /// any follow-up [`WorkspaceEvent`]s for `Host::drive` / `remote::drive`.
    pub fn apply_host_update(
        &mut self,
        update: &HostUpdate,
        now_nanos: u64,
    ) -> Vec<WorkspaceEvent> {
        if let HostUpdate::Alert { title, message } = update {
            self.alerts.push((title.clone(), message.clone()));
        }
        if !self.shell.composer_images.is_empty() {
            self.workspace.keep_composing();
        }
        let applied = self.workspace.apply(update, now_nanos);
        self.sync_shell();
        applied.events
    }

    /// Applies one streamed [`RunEvent`] directly to [`HeadlessWorkspace`] at
    /// `now_nanos` and projects the updated transcript, steps, and run status
    /// into [`RuneShellState`].
    pub fn apply_run_event(
        &mut self,
        event: &RunEvent,
        now_nanos: u64,
    ) -> AppliedEvent {
        let applied = self.workspace.apply_streamed(event, now_nanos);
        self.sync_shell();
        applied
    }

    /// Edits the collaborative composer draft on [`HeadlessWorkspace`] at
    /// `now_nanos`, mirrors the text into [`RuneShellState`], and returns any
    /// causal Class A [`WorkspaceEvent::Ui`] delta produced.
    pub fn edit_composer(
        &mut self,
        now_nanos: u64,
        edit: impl FnOnce(&mut TextFieldState),
    ) -> Option<WorkspaceEvent> {
        let event = self.workspace.edit_composer(now_nanos, edit);
        self.sync_composer_into_shell();
        event
    }

    /// Toggles whether `project_id` is expanded in the sidebar/phone list and
    /// returns the resulting [`WorkspaceEvent::OpenProjects`].
    pub fn toggle_project_open(&mut self, project_id: &str) -> WorkspaceEvent {
        let event = self
            .workspace
            .toggle_project_open(&ProjectId::from(project_id));
        self.sync_shell();
        event
    }

    /// Applies one [`ShellAction`] to [`RuneShellState`], syncs composer edits
    /// and queued [`ShellCommand`]s into [`HeadlessWorkspace`], re-projects
    /// [`RuneShellState`], and returns all [`WorkspaceEvent`]s for the host.
    pub fn apply_shell_action(
        &mut self,
        action: ShellAction,
        now_nanos: u64,
    ) -> Vec<WorkspaceEvent> {
        let mut events = Vec::new();
        if let Some(draft_event) = self.sync_composer_from_shell(now_nanos) {
            events.push(draft_event);
        }
        let activated_model = match &action {
            ShellAction::ActivateModel(id) => Some(id.clone()),
            _ => None,
        };
        let set_effort = match &action {
            ShellAction::SetEffort(effort) => Some(*effort),
            _ => None,
        };
        let set_speed = matches!(&action, ShellAction::SetSpeed(_));
        self.shell.apply(action);
        if let Some(model_id) = activated_model {
            let agent = self.default_agent_name();
            let choice = self.workspace.synced.catalog.models.fit(
                ModelChoice::new(model_id, self.shell.selected_effort)
                    .with_speed(self.shell.selected_speed),
            );
            self.workspace
                .synced
                .catalog
                .models
                .settings
                .set_default(&agent, choice.clone());
            events.push(WorkspaceEvent::SetDefaultModel {
                agent,
                choice,
                class_a: None,
            });
        }
        if set_effort.is_some() || set_speed {
            let agent = self.default_agent_name();
            let mut choice =
                self.workspace.synced.catalog.models.default_for(&agent);
            if let Some(effort) = set_effort {
                choice.effort = effort;
            }
            if set_speed {
                choice.speed = self.shell.selected_speed;
            }
            self.workspace
                .synced
                .catalog
                .models
                .settings
                .set_default(&agent, choice.clone());
            events.push(WorkspaceEvent::SetDefaultModel {
                agent,
                choice,
                class_a: None,
            });
        }
        events.extend(self.drain_shell_commands(now_nanos));
        self.sync_shell();
        events
    }

    /// Drains all queued [`ShellCommand`]s from [`RuneShellState`] and
    /// translates every one into real [`WorkspaceEvent`]s ready for
    /// `Host::drive` (`HostEventsTx`) or `remote::drive` (`RemoteEventsTx`).
    pub fn drain_shell_commands(
        &mut self,
        now_nanos: u64,
    ) -> Vec<WorkspaceEvent> {
        let commands = self.shell.drain_commands();
        let mut events = Vec::with_capacity(commands.len());
        for command in commands {
            match command {
                ShellCommand::NewRun {
                    project_id,
                    prompt,
                    images,
                } => {
                    if let Some(clear_ev) =
                        self.workspace.clear_composer_draft(now_nanos)
                    {
                        events.push(clear_ev);
                    }
                    let project = self.resolve_project_id(project_id);
                    let model = self.active_model_choice();
                    events.push(WorkspaceEvent::NewRun {
                        prompt,
                        model,
                        project,
                        images: images
                            .into_iter()
                            .map(
                                crate::state::ComposerImage::into_image_content,
                            )
                            .collect(),
                        issue: None,
                        request: None,
                    });
                }
                ShellCommand::SendMessage {
                    run_id,
                    prompt,
                    images,
                } => {
                    if let Some(clear_ev) =
                        self.workspace.clear_composer_draft(now_nanos)
                    {
                        events.push(clear_ev);
                    }
                    let model = self.active_model_choice();
                    events.push(WorkspaceEvent::Say {
                        run: AgentRunId(run_id.into()),
                        text: prompt,
                        model,
                        images: images
                            .into_iter()
                            .map(
                                crate::state::ComposerImage::into_image_content,
                            )
                            .collect(),
                        request: None,
                        class_a: None,
                    });
                }
                ShellCommand::StopRun { run_id } => {
                    events.push(WorkspaceEvent::Cancel {
                        run: AgentRunId(run_id.into()),
                    });
                }
                ShellCommand::OpenRoute { route } => {
                    let target = shell_route_to_workspace(&route);
                    events.extend(self.workspace.navigate(target));
                }
                ShellCommand::SelectProject { project_id } => {
                    let id = ProjectId::from(project_id);
                    events.extend(self.workspace.select_project(&id));
                }
                ShellCommand::RunSlashCommand { name, args } => {
                    if let Some(clear_ev) =
                        self.workspace.clear_composer_draft(now_nanos)
                    {
                        events.push(clear_ev);
                    }
                    let prompt = if args.is_empty() {
                        name
                    } else {
                        format!("{name} {args}")
                    };
                    let model = self.active_model_choice();
                    if let Some(run) = self.workspace.composer_target_run() {
                        events.push(WorkspaceEvent::Say {
                            run,
                            text: prompt,
                            model,
                            images: Vec::new(),
                            request: None,
                            class_a: None,
                        });
                    } else if !matches!(
                        self.workspace.route(),
                        Route::Inbox { .. }
                    ) {
                        let project = self.resolve_project_id(None);
                        events.push(WorkspaceEvent::NewRun {
                            prompt,
                            model,
                            project,
                            images: Vec::new(),
                            issue: None,
                            request: None,
                        });
                    }
                }
            }
        }
        events
    }

    /// Renders a Rust or Luau plugin [`Node`] tree into a Rune [`El`] using
    /// [`heiko_ui_tree_rune::Draw`].
    pub fn render_plugin_node<S: 'static>(
        &self,
        node: &Node,
        width: f32,
        compact: bool,
        on_act: Option<OnAct<S>>,
    ) -> El {
        self.render_plugin_node_with_ui(
            None,
            "plugin-node",
            node,
            width,
            compact,
            on_act,
        )
    }

    /// Renders a plugin [`Node`] tree with that plugin's live `UiState` map
    /// attached from [`HeadlessWorkspace::synced`].
    pub fn render_plugin_node_for_plugin<S: 'static>(
        &self,
        plugin: &str,
        id: impl Into<String>,
        node: &Node,
        width: f32,
        compact: bool,
        on_act: Option<OnAct<S>>,
    ) -> El {
        self.render_plugin_node_with_ui(
            Some(plugin),
            id,
            node,
            width,
            compact,
            on_act,
        )
    }

    fn render_plugin_node_with_ui<S: 'static>(
        &self,
        plugin: Option<&str>,
        id: impl Into<String>,
        node: &Node,
        width: f32,
        compact: bool,
        on_act: Option<OnAct<S>>,
    ) -> El {
        let palette = &Palette::HEIKO;
        let mut draw =
            Draw::<S>::new(palette, id).width(width).compact(compact);
        if let Some(plugin_name) = plugin {
            draw = draw.ui(self.workspace.synced.ui_state.of(plugin_name));
        }
        if let Some(handler) = on_act {
            draw = draw.on_act(handler);
        }
        draw.draw(node)
    }

    /// Attaches live `remote::drive` channels to this bridge.
    pub fn attach_remote_channels(&mut self, channels: RemoteChannels) {
        self.remote = Some(channels);
    }

    /// Detaches and returns the attached [`RemoteChannels`], if any.
    pub fn detach_remote_channels(&mut self) -> Option<RemoteChannels> {
        self.remote.take()
    }

    /// Whether [`RemoteChannels`] are currently attached.
    pub fn has_remote_channels(&self) -> bool {
        self.remote.is_some()
    }

    /// Drains all queued [`RemoteOut`] messages from the attached
    /// `remote::drive` channel into [`HeadlessWorkspace`] + [`RuneShellState`]
    /// and flushes outgoing [`WorkspaceEvent`]s into `channels.events_tx`.
    ///
    /// Returns the number of [`RemoteOut`] messages processed.
    pub fn poll_remote(&mut self, now_nanos: u64) -> usize {
        let mut outgoing = self.drain_shell_commands(now_nanos);
        let Some(mut channels) = self.remote.take() else {
            return 0;
        };

        let mut incoming = Vec::new();
        while let Ok(out) = channels.updates_rx.try_recv() {
            incoming.push(out);
        }
        let processed = incoming.len();

        let mut outgoing_ups = Vec::new();
        for out in incoming {
            if let RemoteOut::Host(HostUpdate::Alert { title, message }) = &out
            {
                self.alerts.push((title.clone(), message.clone()));
            }
            if !self.shell.composer_images.is_empty() {
                self.workspace.keep_composing();
            }
            let applied = self.workspace.apply_remote(out, now_nanos);
            outgoing.extend(applied.events);
            outgoing_ups.extend(applied.ups);
            if applied.persist_replica {
                self.needs_replica_persist = true;
                channels
                    .events_tx
                    .save_replica(self.workspace.persisted_replica());
            }
            let ReplicaOutcome::Frontend(out) = applied.outcome else {
                continue;
            };
            match *out {
                RemoteOut::PhoneName(name) => {
                    self.workspace.fields.phone_name.set_text(name);
                }
                RemoteOut::StartPairing(step) => {
                    outgoing.extend(self.workspace.navigate(Route::Pair(step)));
                }
                RemoteOut::NavigateBack => {
                    outgoing.extend(self.workspace.go_back());
                }
                RemoteOut::Alert { title, message } => {
                    self.alerts.push((title, message));
                }
                _ => {}
            }
        }
        for event in outgoing {
            channels.events_tx.send(event);
        }
        for up in outgoing_ups {
            channels.events_tx.send_up(up);
        }
        self.remote = Some(channels);
        self.sync_shell();
        processed
    }

    /// Projects [`HeadlessWorkspace`] state into [`RuneShellState`].
    pub fn sync_shell(&mut self) {
        project_workspace_into_shell(&self.workspace, &mut self.shell);
        self.sync_composer_into_shell();
    }

    fn sync_composer_into_shell(&mut self) {
        self.shell.project_composer_from_workspace(
            self.workspace.composer_draft_key(),
            self.workspace.fields.composer.text(),
        );
    }

    fn sync_composer_from_shell(
        &mut self,
        now_nanos: u64,
    ) -> Option<WorkspaceEvent> {
        let shell_text = self.shell.composer_text().to_owned();
        if self.workspace.fields.composer.text() != shell_text {
            self.workspace.fields.composer.set_text(shell_text);
            self.workspace.composer_changed(now_nanos)
        } else {
            None
        }
    }

    fn default_agent_name(&self) -> String {
        let agent = &self.workspace.synced.catalog.agent;
        if agent.is_empty() {
            "coder".to_owned()
        } else {
            agent.clone()
        }
    }

    fn active_model_choice(&self) -> ModelChoice {
        let models = &self.workspace.synced.catalog.models;
        if let Some(active) = self.shell.models.iter().find(|m| m.active) {
            return models.fit(
                ModelChoice::new(active.id.clone(), self.shell.selected_effort)
                    .with_speed(self.shell.selected_speed),
            );
        }
        models.default_for(&self.default_agent_name())
    }

    fn resolve_project_id(&self, explicit: Option<String>) -> ProjectId {
        explicit
            .map(ProjectId::from)
            .or_else(|| self.workspace.project.clone())
            .or_else(|| {
                self.workspace
                    .synced
                    .catalog
                    .listed_projects()
                    .next()
                    .map(|p| p.id.clone())
            })
            .unwrap_or_default()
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

    let default_agent = if catalog.agent.is_empty() {
        "coder"
    } else {
        catalog.agent.as_str()
    };
    let default_choice = catalog.models.default_for(default_agent);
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

    let person = if catalog.person.trim().is_empty() {
        "you"
    } else {
        catalog.person.as_str()
    };

    let mut inbox = Vec::new();
    let mut inbox_done_items = Vec::new();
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
            let transcript = project_transcript(run, person);

            if workspace.run_in_inbox(run) {
                inbox.push(InboxItem {
                    id: format!("inbox-{}", run.id.0),
                    run_id: run.id.0.to_string(),
                    project_id: project_id.clone(),
                    title: run.title.clone(),
                    summary: attention_summary(&attention, unread),
                    status,
                });
            } else if workspace.run_in_inbox_done(run) {
                inbox_done_items.push(InboxItem {
                    id: format!("inbox-done-{}", run.id.0),
                    run_id: run.id.0.to_string(),
                    project_id: project_id.clone(),
                    title: run.title.clone(),
                    summary: attention_summary(&attention, 0),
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
                transcript,
            }
        })
        .collect();
    shell.inbox = inbox;
    shell.inbox_done_items = inbox_done_items;
    shell.inbox_done =
        matches!(workspace.route(), Route::Inbox { done: true, .. });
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

fn project_tool_card(index: usize, card: &ToolCard) -> SpineStep {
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
    use std::{collections::BTreeMap, rc::Rc, sync::Arc};

    use hegel::{TestCase, generators as gs};
    use heiko_agent::tool::ToolOutput;
    use heiko_ui_plugin::{
        PluginInfo,
        RepoId,
        UiEvent,
        UiState,
        provider::ModelOption,
        tree::{Act, ButtonSize, Kind, Node},
    };
    use heiko_ui_state::{
        catalog::{Project, Repo},
        remote::{Platform, drive},
    };
    use rune::{Env, Runtime};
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

    fn sample_catalog() -> Catalog {
        let mut catalog = Catalog {
            agent: "coder".to_owned(),
            person: "alice".to_owned(),
            ..Catalog::default()
        };
        let repo_a = Repo {
            id: RepoId("repo-a".to_owned()),
            project: ProjectId("proj-alpha".to_owned()),
            name: "alpha-core".to_owned(),
            path: "/tmp/alpha".to_owned(),
            trunk: Some("main".to_owned()),
            open_prs: 2,
            ..Repo::default()
        };
        let repo_b = Repo {
            id: RepoId("repo-b".to_owned()),
            project: ProjectId("proj-beta".to_owned()),
            name: "beta-docs".to_owned(),
            path: "/tmp/beta".to_owned(),
            trunk: Some("trunk".to_owned()),
            open_prs: 0,
            ..Repo::default()
        };
        catalog.projects = vec![
            Project::new("proj-alpha", "Alpha", [RepoId("repo-a".to_owned())]),
            Project::new("proj-beta", "Beta", [RepoId("repo-b".to_owned())]),
        ];
        catalog.repos = vec![repo_a, repo_b];
        catalog.models.options = vec![
            ModelOption {
                id: "gpt-5.4".to_owned(),
                name: Some("GPT-5.4".to_owned()),
                context: 256_000,
                reasoning: true,
                speeds: Vec::new(),
                efforts: Vec::new(),
                provider: "openai".to_owned(),
                provider_label: "OpenAI".to_owned(),
                tier: None,
            },
            ModelOption {
                id: "claude-sonnet-4".to_owned(),
                name: Some("Claude Sonnet 4".to_owned()),
                context: 200_000,
                reasoning: true,
                speeds: Vec::new(),
                efforts: Vec::new(),
                provider: "anthropic".to_owned(),
                provider_label: "Anthropic".to_owned(),
                tier: None,
            },
        ];
        catalog.plugins = vec![PluginInfo {
            name: "checks".to_owned(),
            description: "Runs verification checks".to_owned(),
            ..PluginInfo::default()
        }];
        catalog
    }

    fn live_runner(width: f32) -> crate::RuneScreenRunner {
        let workspace = HeadlessWorkspace::new(test_replica());
        crate::RuneScreenRunner::new(
            RuneShellState::from_workspace(workspace, width),
            (width, 900.0),
        )
    }

    #[test]
    fn live_workspace_projection_streams_transcript_and_spine_steps() {
        let mut runner = live_runner(1440.0);
        let catalog = sample_catalog();
        runner
            .state_mut()
            .apply_host_update(&HostUpdate::catalog(catalog), 10);

        let run_id = AgentRunId("run-stream-1".into());
        let mut run = RunView::new(
            run_id.clone(),
            "Streamed bridge run",
            "coder",
            "gpt-5.4",
        );
        run.project = ProjectId("proj-alpha".to_owned());
        run.repos = vec![RepoId("repo-a".to_owned())];
        run.items
            .push(Item::User("Inspect bridge projection".to_owned()));
        runner
            .state_mut()
            .apply_host_update(&HostUpdate::Run(Box::new(run)), 20);
        runner.open(ShellRoute::Run(run_id.0.to_string()));

        runner.state_mut().apply_run_event(
            &RunEvent::TurnStart {
                run: run_id.clone(),
                turn: 1,
            },
            30,
        );
        runner.state_mut().apply_run_event(
            &RunEvent::ToolStart {
                run: run_id.clone(),
                call_id: "call-1".to_owned(),
                tool: Arc::from("read"),
                args: json!({ "path": "crates/heiko-ui-rune/src/bridge.rs" }),
                parent: None,
            },
            40,
        );

        let summary = runner
            .state()
            .runs
            .iter()
            .find(|r| r.id == "run-stream-1")
            .expect("projected run");
        assert_eq!(summary.status, RunStatus::Running);
        assert!(summary.transcript.iter().any(|item| matches!(
            item,
            TranscriptItem::Step { id, step }
                if id == "call-1"
                    && step.verb == "read"
                    && step.kind == ToolKind::Look
                    && step.state == SpineStepState::Running
        )));

        runner.state_mut().apply_run_event(
            &RunEvent::ToolEnd {
                run: run_id.clone(),
                call_id: "call-1".to_owned(),
                output: Arc::new(ToolOutput::text("ok\nline2")),
                is_error: false,
                parent: None,
            },
            50,
        );
        runner.state_mut().apply_run_event(
            &RunEvent::TextDelta {
                run: run_id.clone(),
                parent: None,
                delta: "Bridge projection ".to_owned(),
            },
            60,
        );
        runner.state_mut().apply_run_event(
            &RunEvent::TextDelta {
                run: run_id.clone(),
                parent: None,
                delta: "is live.".to_owned(),
            },
            70,
        );
        runner.state_mut().apply_run_event(
            &RunEvent::RunEnd {
                run: run_id,
                parent: None,
                stop: StopReason::Stop,
                cost: 0.0,
            },
            80,
        );

        runner.invalidate();
        runner.settle();
        assert!(runner.elements().iter().any(|element| {
            element.text.as_deref() == Some("Bridge projection is live.")
        }));
        let summary = runner
            .state()
            .runs
            .iter()
            .find(|r| r.id == "run-stream-1")
            .expect("projected run after completion");
        assert_eq!(summary.status, RunStatus::Done);
        assert!(summary.transcript.iter().any(|item| matches!(
            item,
            TranscriptItem::Step { id, step }
                if id == "call-1" && step.state == SpineStepState::Done
        )));
        assert!(summary.transcript.iter().any(|item| matches!(
            item,
            TranscriptItem::Assistant { body, .. }
                if body == "Bridge projection is live."
        )));
    }

    #[test]
    fn live_workspace_projection_dispatches_new_runs_replies_and_cancellation()
    {
        let mut runner = live_runner(1440.0);
        runner
            .state_mut()
            .apply_host_update(&HostUpdate::catalog(sample_catalog()), 10);
        runner.open(ShellRoute::NewRun);
        runner.state_mut().take_workspace_events();
        runner.set_composer("Implement Rune bridge");
        let draft = runner.state_mut().take_workspace_events();
        assert!(
            matches!(draft.as_slice(), [WorkspaceEvent::Ui { event, .. }]
            if event.key == "draft.new.proj-alpha")
        );
        assert_eq!(runner.state().composer_text(), "Implement Rune bridge");
        runner.state_mut().apply(ShellAction::SubmitPrompt);
        let events = runner.state_mut().take_workspace_events();
        let changes: Vec<_> = events
            .iter()
            .filter(|event| matches!(event, WorkspaceEvent::NewRun { .. }))
            .collect();
        assert!(
            matches!(changes.as_slice(), [WorkspaceEvent::NewRun { prompt, project, request: Some(_), .. }]
            if prompt == "Implement Rune bridge" && project.as_str() == "proj-alpha")
        );

        let run_id = AgentRunId("run-live-9".into());
        let mut run =
            RunView::new(run_id.clone(), "Live run", "coder", "gpt-5.4");
        run.project = ProjectId("proj-alpha".into());
        runner
            .state_mut()
            .apply_host_update(&HostUpdate::Run(Box::new(run)), 40);
        runner.open(ShellRoute::Run(run_id.0.to_string()));
        runner.state_mut().take_workspace_events();
        runner.set_composer("Add tests");
        runner.state_mut().apply(ShellAction::SubmitPrompt);
        let events = runner.state_mut().take_workspace_events();
        let messages: Vec<_> = events
            .iter()
            .filter(|event| matches!(event, WorkspaceEvent::Say { .. }))
            .collect();
        assert!(
            matches!(messages.as_slice(), [WorkspaceEvent::Say { run, text, request: Some(_), .. }]
            if run == &run_id && text == "Add tests")
        );

        runner.state_mut().apply_run_event(
            &RunEvent::TurnStart {
                run: run_id.clone(),
                turn: 1,
            },
            60,
        );
        runner.state_mut().take_workspace_events();
        runner.state_mut().apply(ShellAction::StopActiveRun);
        let events = runner.state_mut().take_workspace_events();
        assert!(
            matches!(events.as_slice(), [WorkspaceEvent::Cancel { run }] if run == &run_id)
        );

        runner
            .state_mut()
            .select_workspace_project(&ProjectId("proj-beta".into()));
        let events = runner.state_mut().take_workspace_events();
        assert!(events.iter().any(|event| matches!(event,
            WorkspaceEvent::OpenProjects(projects) if projects.iter().any(|project| project.as_str() == "proj-beta")
        )));
    }

    struct PluginTestState {
        bridge: RuneAppBridge,
        node: Node,
        acts: Vec<Act>,
    }

    fn plugin_test_view(
        state: &PluginTestState,
        _cx: &mut rune::Cx<PluginTestState>,
    ) -> El {
        let on_act: OnAct<PluginTestState> =
            Rc::new(|s: &mut PluginTestState, act: Act| {
                s.acts.push(act);
            });
        state
            .bridge
            .render_plugin_node(&state.node, 480.0, false, Some(on_act))
    }

    #[test]
    fn render_plugin_node_renders_inside_rune_runtime_and_dispatches_act() {
        let node = Node::row([
            Node::text("Plugin panel"),
            Node::button(
                "Run check",
                Kind::Primary,
                ButtonSize::Small,
                "run_check",
                json!({ "target": "all" }),
            ),
        ]);

        let state = PluginTestState {
            bridge: RuneAppBridge::new(test_replica(), 1200.0),
            node,
            acts: Vec::new(),
        };

        let mut runtime = Runtime::new(
            state,
            plugin_test_view,
            (800.0, 600.0),
            Env::new(true, 1.0),
        );
        runtime.frame(0.0);
        runtime.settle_all();

        let elements = runtime.elements();
        assert!(
            elements.iter().any(|el| {
                el.text
                    .as_deref()
                    .is_some_and(|t| t.contains("Plugin panel"))
            }),
            "expected rendered plugin text, got {elements:#?}"
        );
        assert!(
            elements.iter().any(|el| {
                el.text.as_deref().is_some_and(|t| t.contains("Run check"))
            }),
            "expected rendered plugin button, got {elements:#?}"
        );

        let button_target = elements
            .iter()
            .find(|el| {
                el.text.as_deref().is_some_and(|t| t.contains("Run check"))
            })
            .map(|el| {
                el.key
                    .clone()
                    .or_else(|| el.test_id.clone())
                    .unwrap_or_else(|| el.path.clone())
            })
            .expect("plugin button target");
        runtime
            .try_click(&button_target)
            .expect("click plugin button");
        runtime.frame(0.0);

        assert!(
            runtime.state.acts.iter().any(|act| matches!(
                act,
                Act::Plugin { action, args }
                    if action == "run_check" && args == &json!({ "target": "all" })
            )),
            "expected Act::Plugin(run_check), got {:?}",
            runtime.state.acts
        );
    }

    #[test]
    fn attach_and_poll_remote_channels_drains_updates_and_flushes_events() {
        let dir = std::env::temp_dir()
            .join(format!("heiko-rune-bridge-remote-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");

        let platform = Platform {
            dir: dir.clone(),
            scan: Arc::new(|| Ok(None)),
            name: "RunePhone".to_owned(),
        };
        let channels = drive(platform).expect("start remote driver");
        let handle = channels.handle.clone();

        let mut bridge = RuneAppBridge::new(test_replica(), 390.0);
        bridge.attach_remote_channels(channels);
        assert!(bridge.has_remote_channels());

        // Give the background Tokio remote driver a moment to emit initial
        // cold-start RemoteOuts (PhoneName + StartPairing(Welcome)).
        let mut total_processed = 0usize;
        for step in 0..40 {
            total_processed += bridge.poll_remote(100 + step);
            if bridge.shell.route == ShellRoute::Pairing
                && bridge.workspace.fields.phone_name.text() == "RunePhone"
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            total_processed > 0,
            "expected cold-start RemoteOut messages from remote::drive"
        );
        assert_eq!(bridge.workspace.fields.phone_name.text(), "RunePhone");
        assert_eq!(bridge.shell.route, ShellRoute::Pairing);

        // Queue a shell command and verify poll_remote drains & flushes it.
        bridge.shell.apply(ShellAction::Navigate(ShellRoute::Inbox));
        assert!(!bridge.shell.commands.is_empty());
        let _ = bridge.poll_remote(500);
        assert!(bridge.shell.commands.is_empty());
        assert_eq!(bridge.shell.route, ShellRoute::Inbox);

        let _ = bridge.detach_remote_channels();
        handle.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -----------------------------------------------------------------------
    // Property-based state machine (`#[hegel::state_machine]`)
    // -----------------------------------------------------------------------

    #[derive(Debug, Clone, Copy, hegel::PrettyPrintable)]
    enum LiveStep {
        OpenRun,
        Preview,
        Inbox,
        NewRun,
        SelectProject,
        ChangeDefault,
        HostCatalog,
        HostUi,
        AddRun,
        Start,
        StreamText,
        StreamTool,
        Finish,
        Edit,
        SubmitAndNavigate,
        Cancel,
    }

    #[derive(Clone, PartialEq, Eq)]
    enum Screen {
        Run(String),
        Preview(String),
        EmptyInbox,
        NewRun,
        Models,
    }

    struct ProjectedRun {
        id: String,
        project: &'static str,
        title: String,
        text: String,
        tools: Vec<String>,
        running: bool,
        cancelling: bool,
    }

    fn choose_screen(runner: &mut crate::RuneScreenRunner, screen: &Screen) {
        runner.state_mut().navigate_workspace(match screen {
            Screen::Run(run) => Route::Run(AgentRunId(run.clone().into())),
            Screen::Preview(run) => Route::Inbox {
                done: false,
                item: Some(format!("inbox-{run}")),
            },
            Screen::EmptyInbox => Route::inbox(),
            Screen::NewRun => Route::NewRun,
            Screen::Models => Route::Models,
        });
    }

    fn insert_projected_run(
        runner: &mut crate::RuneScreenRunner,
        runs: &mut Vec<ProjectedRun>,
        project: &'static str,
        now: u64,
    ) {
        let id = format!("live-{}", runs.len() + 1);
        let title = format!("Run {}", runs.len() + 1);
        let mut run = RunView::new(
            AgentRunId(id.clone().into()),
            &title,
            "coder",
            "gpt-5.4",
        );
        run.project = ProjectId::from(project);
        run.status = ViewRunStatus::Finished(StopReason::Stop);
        run.main_conflicts = Some(heiko_ui_state::queue::MainConflicts {
            files: vec!["fixture.md".into()],
            ..Default::default()
        });
        runner
            .state_mut()
            .apply_host_update(&HostUpdate::Run(Box::new(run)), now);
        runs.push(ProjectedRun {
            id,
            title,
            project,
            text: String::new(),
            tools: Vec::new(),
            running: false,
            cancelling: false,
        });
    }

    #[hegel::test(test_cases = 100)]
    fn live_workspace_projection_preserves_state_and_dispatch(tc: TestCase) {
        use LiveStep::*;
        const PROJECTS: [&str; 2] = ["proj-alpha", "proj-beta"];
        let width = tc.draw(gs::sampled_from(vec![390.0_f32, 900.0, 1440.0]));
        let steps = tc.draw(
            gs::vecs(gs::sampled_from(vec![
                OpenRun,
                Preview,
                Inbox,
                NewRun,
                SelectProject,
                ChangeDefault,
                HostCatalog,
                HostUi,
                AddRun,
                Start,
                StreamText,
                StreamTool,
                Finish,
                Edit,
                SubmitAndNavigate,
                Cancel,
            ]))
            .min_size(40)
            .max_size(40),
        );
        let mut runner = live_runner(width);
        let mut project = PROJECTS[0];
        let mut screen = Screen::EmptyInbox;
        let mut runs: Vec<ProjectedRun> = Vec::new();
        let mut drafts = BTreeMap::<String, String>::new();
        let mut submitted = HashSet::new();
        let mut model = "gpt-5.4";
        let mut panel = None;
        let mut catalog = sample_catalog();
        catalog
            .models
            .settings
            .set_default("coder", ModelChoice::new(model, Effort::Medium));
        runner
            .state_mut()
            .apply_host_update(&HostUpdate::catalog(catalog), 1);
        // The first empty Inbox is exercised before seeding the two projects.
        runner
            .state_mut()
            .set_composer_text("No run can receive this");
        runner.state_mut().apply(ShellAction::SubmitPrompt);
        assert!(runner.state_mut().take_workspace_events().is_empty());
        runner.state_mut().set_composer_text("");

        let draft_key = |screen: &Screen, project: &str| match screen {
            Screen::Run(id) | Screen::Preview(id) => {
                Some(format!("draft.run.{id}"))
            }
            Screen::NewRun => Some(format!("draft.new.{project}")),
            Screen::EmptyInbox | Screen::Models => None,
        };

        for (i, step) in steps.into_iter().enumerate() {
            let now = 20 + i as u64;
            let chosen = runs.iter().rposition(|run| run.project == project);
            let key = draft_key(&screen, project);
            let mut expected_message = None;
            let mut expected_cancel = None;
            let mut cleared = None;
            let mut changed_draft = None;
            let mut chosen_default = None;
            match step {
                AddRun => {
                    let target = PROJECTS[i % PROJECTS.len()];
                    insert_projected_run(&mut runner, &mut runs, target, now);
                }
                OpenRun if chosen.is_some() => {
                    let id = runs[chosen.unwrap()].id.clone();
                    screen = Screen::Run(id);
                    choose_screen(&mut runner, &screen);
                }
                Inbox if chosen.is_none() => {
                    screen = Screen::EmptyInbox;
                    choose_screen(&mut runner, &screen);
                }
                Inbox | Preview => {
                    if let Some(run) = runs
                        .iter()
                        .rfind(|run| run.project == project && !run.running)
                    {
                        screen = Screen::Preview(run.id.clone());
                        choose_screen(&mut runner, &screen);
                    }
                }
                NewRun => {
                    screen = Screen::NewRun;
                    choose_screen(&mut runner, &screen);
                }
                SelectProject => {
                    project = if project == PROJECTS[0] {
                        PROJECTS[1]
                    } else {
                        PROJECTS[0]
                    };
                    runner
                        .state_mut()
                        .select_workspace_project(&ProjectId::from(project));
                    screen = if let Some(run) = runs
                        .iter()
                        .rfind(|run| run.project == project && !run.running)
                    {
                        Screen::Preview(run.id.clone())
                    } else if runs.iter().any(|run| run.project == project) {
                        Screen::Models
                    } else {
                        Screen::EmptyInbox
                    };
                    choose_screen(&mut runner, &screen);
                }
                ChangeDefault => {
                    model = if model == "gpt-5.4" {
                        "claude-sonnet-4"
                    } else {
                        "gpt-5.4"
                    };
                    runner
                        .state_mut()
                        .apply(ShellAction::ActivateModel(model.into()));
                    chosen_default = Some(model);
                }
                HostCatalog => {
                    let mut updated = sample_catalog();
                    updated.models.settings.set_default(
                        "coder",
                        ModelChoice::new(model, Effort::Medium),
                    );
                    runner
                        .state_mut()
                        .apply_host_update(&HostUpdate::catalog(updated), now);
                }
                HostUi => {
                    panel = Some(i % 2 == 0);
                    let mut ui = UiState::default();
                    ui.apply(&UiEvent {
                        plugin: "checks".into(),
                        key: "panel.open".into(),
                        value: Some(json!(i % 2 == 0)),
                    });
                    runner
                        .state_mut()
                        .apply_host_update(&HostUpdate::UiState(ui), now);
                }
                Start | StreamText | StreamTool | Finish
                    if chosen.is_some()
                        && !(matches!(step, Start)
                            && matches!(screen, Screen::Preview(_))) =>
                {
                    let row = &mut runs[chosen.unwrap()];
                    let run = AgentRunId(row.id.clone().into());
                    let event = match step {
                        Start => {
                            row.running = true;
                            RunEvent::TurnStart {
                                run,
                                turn: i as u32 + 1,
                            }
                        }
                        StreamText => {
                            let delta = format!("chunk-{i}. ");
                            row.text.push_str(&delta);
                            RunEvent::TextDelta {
                                run,
                                parent: None,
                                delta,
                            }
                        }
                        StreamTool => {
                            let call_id = format!("call-{i}");
                            row.tools.push(call_id.clone());
                            RunEvent::ToolStart {
                                run,
                                call_id,
                                tool: Arc::from("read"),
                                args: json!({"path":"src/lib.rs"}),
                                parent: None,
                            }
                        }
                        Finish => {
                            row.running = false;
                            row.cancelling = false;
                            RunEvent::RunEnd {
                                run,
                                parent: None,
                                stop: StopReason::Stop,
                                cost: 0.0,
                            }
                        }
                        _ => unreachable!(),
                    };
                    runner.state_mut().apply_run_event(&event, now);
                }
                Edit if key.is_some() => {
                    let key = key.clone().unwrap();
                    let text = format!("typed-{i}");
                    drafts.insert(key.clone(), text.clone());
                    runner.state_mut().set_composer_text(text);
                    changed_draft = Some(key);
                }
                SubmitAndNavigate => {
                    if let Some(key) = key {
                        let prompt = format!("/plan  note {i}");
                        runner.state_mut().set_composer_text(prompt.clone());
                        changed_draft = Some(key.clone());
                        runner.state_mut().apply(ShellAction::SubmitPrompt);
                        expected_message = Some((key.clone(), prompt, model));
                        cleared = Some(key.clone());
                        drafts.remove(&key);
                    }
                    screen = Screen::Models;
                    choose_screen(&mut runner, &screen);
                }
                Cancel => {
                    if let Screen::Run(id) = &screen {
                        let run =
                            runs.iter_mut().find(|run| &run.id == id).unwrap();
                        if run.running && !run.cancelling {
                            expected_cancel = Some(id.clone());
                            run.cancelling = true;
                        }
                    }
                    runner.state_mut().apply(ShellAction::StopActiveRun);
                }
                _ => {}
            }
            // When the first run arrives, select its preview explicitly.
            if matches!(screen, Screen::EmptyInbox)
                && let Some(run) =
                    runs.iter().rfind(|run| run.project == project)
            {
                screen = Screen::Preview(run.id.clone());
                choose_screen(&mut runner, &screen);
            }

            let mut changes = Vec::new();
            let mut cancels = Vec::new();
            let mut clears = Vec::new();
            let mut edits = Vec::new();
            let mut defaults = Vec::new();
            for event in runner.state_mut().take_workspace_events() {
                match event {
                    WorkspaceEvent::Say {
                        run,
                        text,
                        model,
                        request,
                        ..
                    } => {
                        let request = request
                            .expect("reply must have a request identity");
                        assert!(submitted.insert(request));
                        changes.push((
                            format!("draft.run.{run}"),
                            text,
                            model.model,
                        ));
                    }
                    WorkspaceEvent::NewRun {
                        project,
                        prompt,
                        model,
                        request,
                        ..
                    } => {
                        let request = request
                            .expect("launch must have a request identity");
                        assert!(submitted.insert(request));
                        changes.push((
                            format!("draft.new.{project}"),
                            prompt,
                            model.model,
                        ));
                    }
                    WorkspaceEvent::Cancel { run } => {
                        cancels.push(run.0.to_string())
                    }
                    WorkspaceEvent::Ui {
                        event,
                        class_a: Some(class_a),
                    } if event.plugin == "heiko-composer" => {
                        assert!(class_a.delta.is_some());
                        if event.value.is_none() {
                            clears.push(event.key);
                        } else {
                            edits.push(event.key);
                        }
                    }
                    WorkspaceEvent::SetDefaultModel {
                        agent, choice, ..
                    } => {
                        assert_eq!(agent, "coder");
                        defaults.push(choice.model);
                    }
                    _ => {}
                }
            }
            assert_eq!(
                changes,
                expected_message
                    .into_iter()
                    .map(|(key, text, model)| (key, text, model.to_owned()))
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                cancels,
                expected_cancel.into_iter().collect::<Vec<_>>()
            );
            assert_eq!(clears, cleared.into_iter().collect::<Vec<_>>());
            assert_eq!(edits, changed_draft.into_iter().collect::<Vec<_>>());
            assert_eq!(
                defaults,
                chosen_default.into_iter().collect::<Vec<_>>()
            );
            assert!(runner.state_mut().drain_commands().is_empty());

            let shell = runner.state();
            assert_eq!(
                shell
                    .projects
                    .iter()
                    .map(|row| (
                        row.id.as_str(),
                        row.name.as_str(),
                        row.repo_count
                    ))
                    .collect::<Vec<_>>(),
                [(PROJECTS[0], "Alpha", 1), (PROJECTS[1], "Beta", 1)]
            );
            assert_eq!(
                shell.active_workspace_project_id(),
                Some(ProjectId::from(project))
            );
            assert_eq!(shell.active_model_choice().model, model);
            let expected_route = match &screen {
                Screen::Run(id) => ShellRoute::Run(id.clone()),
                Screen::EmptyInbox | Screen::Preview(_) => ShellRoute::Inbox,
                Screen::NewRun => ShellRoute::NewRun,
                Screen::Models => ShellRoute::Models,
            };
            assert_eq!(shell.route, expected_route);
            let key = draft_key(&screen, project);
            let expected_draft = key.as_ref().map(|key| {
                drafts.get(key).map(String::as_str).unwrap_or_default()
            });
            if let Some(visible) = expected_draft {
                assert_eq!(shell.composer_text(), visible);
            } else {
                assert!(!shell.has_active_composer());
            }
            shell.with_workspace(|ws| {
                assert_eq!(ws.composer_draft_key(), key);
                if let Some(visible) = expected_draft {
                    assert_eq!(ws.fields.composer.text(), visible);
                }
                assert_eq!(
                    ws.synced
                        .ui_state
                        .of("checks")
                        .get("panel.open")
                        .and_then(serde_json::Value::as_bool),
                    panel,
                );
            });
            assert_eq!(shell.runs.len(), runs.len());
            for expected in &runs {
                let row = shell
                    .runs
                    .iter()
                    .find(|row| row.id == expected.id)
                    .unwrap();
                assert_eq!(
                    (&row.title, row.project_id.as_str()),
                    (&expected.title, expected.project)
                );
                assert_eq!(
                    row.status,
                    if expected.running {
                        RunStatus::Running
                    } else {
                        RunStatus::Waiting
                    }
                );
                let text: String = row
                    .transcript
                    .iter()
                    .filter_map(|part| match part {
                        TranscriptItem::Assistant { body, .. } => {
                            Some(body.as_str())
                        }
                        _ => None,
                    })
                    .collect();
                assert_eq!(text, expected.text);
                let tools: Vec<_> = row
                    .transcript
                    .iter()
                    .filter_map(|part| match part {
                        TranscriptItem::Step { id, .. } => Some(id),
                        _ => None,
                    })
                    .collect();
                assert_eq!(tools, expected.tools.iter().collect::<Vec<_>>());
            }
        }
    }

    fn plugin_ui_state_view(
        state: &PluginTestState,
        _cx: &mut rune::Cx<PluginTestState>,
    ) -> El {
        state.bridge.render_plugin_node_for_plugin(
            "demo",
            "demo-sec",
            &state.node,
            600.0,
            false,
            None::<OnAct<PluginTestState>>,
        )
    }

    #[test]
    fn render_plugin_node_for_plugin_passes_live_ui_state() {
        let mut bridge = RuneAppBridge::new(test_replica(), 1200.0);
        let mut ui_state = UiState::default();
        ui_state.apply(&UiEvent {
            plugin: "demo".to_owned(),
            key: heiko_ui_plugin::tree::open_key("sec-1"),
            value: Some(json!(true)),
        });
        bridge.apply_host_update(&HostUpdate::UiState(ui_state), 10);

        let node = Node::Section {
            id: "sec-1".to_owned(),
            title: "Details".to_owned(),
            open: false,
            small: false,
            lead: Vec::new(),
            children: vec![Node::text("Expanded body")],
        };
        let ui_map: &BTreeMap<String, serde_json::Value> =
            bridge.workspace.synced.ui_state.of("demo");
        assert_eq!(
            ui_map.get(&heiko_ui_plugin::tree::open_key("sec-1")),
            Some(&json!(true))
        );

        let state = PluginTestState {
            bridge,
            node,
            acts: Vec::new(),
        };
        let mut runtime = Runtime::new(
            state,
            plugin_ui_state_view,
            (800.0, 600.0),
            Env::new(true, 1.0),
        );
        runtime.frame(0.0);
        runtime.settle_all();
        assert!(runtime.elements().iter().any(|el| {
            el.text
                .as_deref()
                .is_some_and(|t| t.contains("Expanded body"))
        }));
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
