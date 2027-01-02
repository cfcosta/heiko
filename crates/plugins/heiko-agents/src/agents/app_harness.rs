//! Live harness context assembly, in-memory view caching, and validated
//! side-effect execution for Luau apps.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, ensure};
use heiko_ui_plugin::{
    AgentName,
    agents::{
        Actor,
        AgentId,
        DeliveryControl,
        Directory,
        Handoff,
        Hop,
        NoticeKind,
        ServerAccess,
        apps::{
            App,
            AppEffect,
            AppId,
            Editor,
            Export,
            Place,
            ReadSource,
            Sheet,
            Submit,
            View,
            ViewVersion,
        },
        mcp_namespace,
        work::Sender,
    },
    client_surface::canonical_digest,
};
use serde_json::{Map, Value, json};

use super::{Agents, worked};
use crate::{Agent, AgentAction, Overview, Status, clock, registry::Revision};

#[derive(Clone)]
pub(super) struct LiveViewEntry {
    pub(super) code: Revision,
    pub(super) data_version: ViewVersion,
    pub(super) fingerprint: String,
    pub(super) live_version: ViewVersion,
    pub(super) view: View,
}

#[derive(Default)]
pub(super) struct LiveViewCache {
    entries: std::sync::Mutex<BTreeMap<AppId, LiveViewEntry>>,
}

impl LiveViewCache {
    pub(super) fn get(&self, app: &AppId) -> Option<LiveViewEntry> {
        self.entries.lock().expect("not poisoned").get(app).cloned()
    }

    pub(super) fn put(&self, app: AppId, entry: LiveViewEntry) {
        self.entries
            .lock()
            .expect("not poisoned")
            .insert(app, entry);
    }

    pub(super) fn invalidate(&self, app: &AppId) {
        self.entries.lock().expect("not poisoned").remove(app);
    }
}

fn status_label(status: &Status) -> (&'static str, bool, Option<&str>) {
    match status {
        Status::Waiting => ("waiting", false, None),
        Status::Working => ("working", false, None),
        Status::Paused => ("paused", true, None),
        Status::AtCap => ("at_cap", false, None),
        Status::Broken { error, paused } => {
            ("broken", *paused, Some(error.as_str()))
        }
    }
}

fn project_agents(agents: &[Agent]) -> Value {
    Value::Array(
        agents
            .iter()
            .map(|agent| {
                let (state, paused, error) = status_label(&agent.status);
                json!({
                    "name": agent.name,
                    "purpose": agent.purpose,
                    "status": state,
                    "paused": paused,
                    "error": error,
                    "used_today": agent.used_today,
                    "daily_cap": agent.settings.daily_cap,
                    "grant_tokens": agent.grant.tokens,
                    "queued": agent.queued,
                    "last_at": agent.last.as_ref().map(|l| l.at),
                    "last_line": agent.last.as_ref().map(|l| l.line.as_str()),
                    "model": agent.settings.model,
                    "effort": agent.settings.effort,
                    "triggers": agent.triggers.len(),
                    "notices_count": agent.notices.len(),
                    "scheduled_count": agent.scheduled.len(),
                })
            })
            .collect(),
    )
}

fn project_notices(agents: &[Agent]) -> Value {
    let mut out = Vec::new();
    for agent in agents {
        for notice in &agent.notices {
            let entry = match &notice.kind {
                NoticeKind::Repository { request } => json!({
                    "agent": agent.name,
                    "id": notice.id,
                    "at": notice.at,
                    "kind": "repository",
                    "text": notice.text,
                    "repo": request.repo,
                }),
                NoticeKind::Choices { choices } => json!({
                    "agent": agent.name,
                    "id": notice.id,
                    "at": notice.at,
                    "kind": "ask",
                    "text": notice.text,
                    "choices": choices,
                }),
                NoticeKind::FreeText => json!({
                    "agent": agent.name,
                    "id": notice.id,
                    "at": notice.at,
                    "kind": "ask",
                    "text": notice.text,
                }),
                NoticeKind::Reminder { .. } => json!({
                    "agent": agent.name,
                    "id": notice.id,
                    "at": notice.at,
                    "kind": "reminder",
                    "text": notice.text,
                }),
                NoticeKind::Note => json!({
                    "agent": agent.name,
                    "id": notice.id,
                    "at": notice.at,
                    "kind": "note",
                    "text": notice.text,
                }),
            };
            out.push(entry);
        }
    }
    Value::Array(out)
}

fn project_schedules(agents_host: &Agents, agents: &[Agent]) -> Value {
    let mut out = Vec::new();
    for agent in agents {
        for item in &agent.scheduled {
            out.push(json!({
                "agent": agent.name,
                "id": item.timer.id,
                "name": item.name,
                "action": item.timer.action,
                "label": item.timer.when.label(),
                "next": item.timer.next,
                "next_local": agents_host.local_time(item.timer.next),
                "note": item.timer.note,
            }));
        }
    }
    Value::Array(out)
}

fn project_handoffs(agents: &[Agent], handoffs: &[Handoff]) -> Value {
    let names: BTreeMap<AgentId, &str> =
        agents.iter().map(|a| (a.id, a.name.as_str())).collect();
    Value::Array(
        handoffs
            .iter()
            .map(|h| {
                json!({
                    "sender": match &h.sender {
                        Sender::Agent(agent) => {
                            names.get(agent).copied().unwrap_or("unknown")
                        }
                        Sender::App(app) => app.as_str(),
                    },
                    "recipient": names.get(&h.recipient).copied().unwrap_or("unknown"),
                    "title": h.title,
                    "delivery": h.delivery,
                })
            })
            .collect(),
    )
}

impl Agents {
    /// Assemble only the harness slices declared in `reads`.
    /// Static apps (`reads.is_empty()`) get an empty map with zero I/O.
    pub(super) async fn app_context_from_overview(
        &self,
        reads: &BTreeSet<ReadSource>,
        agents: &[Agent],
        handoffs: &[Handoff],
    ) -> Map<String, Value> {
        let mut ctx = Map::new();
        if reads.is_empty() {
            return ctx;
        }
        if reads.contains(&ReadSource::Agents) {
            ctx.insert("agents".to_owned(), project_agents(agents));
        }
        if reads.contains(&ReadSource::Notices) {
            ctx.insert("notices".to_owned(), project_notices(agents));
        }
        if reads.contains(&ReadSource::Schedules) {
            ctx.insert("schedules".to_owned(), project_schedules(self, agents));
        }
        if reads.contains(&ReadSource::Handoffs) {
            ctx.insert(
                "handoffs".to_owned(),
                project_handoffs(agents, handoffs),
            );
        }
        if reads.contains(&ReadSource::Issues) {
            let mut all_issues = Vec::new();
            if let Some(tracker) = self.0.env.tracker() {
                for agent in agents {
                    if let Ok(list) = tracker.list(&agent.id.scope()).await {
                        for issue in list {
                            all_issues.push(json!({
                                "owner": agent.name,
                                "id": issue.id,
                                "title": issue.title,
                                "description": issue.description,
                                "status": issue.column,
                                "priority": issue.priority,
                                "created": issue.created,
                                "runs": issue.runs,
                                "waits_on": issue.waits_on.len(),
                            }));
                        }
                    }
                }
            }
            ctx.insert("issues".to_owned(), Value::Array(all_issues));
        }
        if reads.contains(&ReadSource::Memory) {
            let mut all_memory = Vec::new();
            if let Some(tracker) = self.0.env.tracker() {
                for agent in agents {
                    if let Ok(summary) =
                        tracker.memory_summary(&agent.id.scope()).await
                    {
                        all_memory.push(json!({
                            "owner": agent.name,
                            "notes": summary["notes"],
                            "edited": summary["edited"],
                        }));
                    }
                }
            }
            ctx.insert("memory".to_owned(), Value::Array(all_memory));
        }
        if reads.contains(&ReadSource::Mcp) {
            let statuses = self.0.env.mcp_server_statuses().await;
            ctx.insert("mcp".to_owned(), json!(statuses));
        }
        if reads.contains(&ReadSource::Models) {
            let live_models = self.live_models();
            let default_model = (!live_models.is_empty())
                .then(|| crate::default_model_in(&live_models));
            ctx.insert(
                "models".to_owned(),
                json!({
                    "default": default_model,
                    "available": live_models,
                }),
            );
        }
        if reads.contains(&ReadSource::Repos) {
            let mut repos = Vec::new();
            if let Some(conversations) = self.0.env.conversations() {
                for agent in agents {
                    if let Ok(access) =
                        conversations.agent_repositories_summary(agent.id).await
                    {
                        repos.push(json!({
                            "agent": agent.name,
                            "repositories": access.repositories,
                            "github": access.github,
                        }));
                    }
                }
            }
            ctx.insert("repos".to_owned(), Value::Array(repos));
        }
        if reads.contains(&ReadSource::Work) {
            let clock = self.0.clock.as_ref();
            match self.0.env.spent_since(worked::since(clock)).await {
                Ok(spent) => {
                    let names = agents
                        .iter()
                        .map(|agent| {
                            (agent.id.to_string(), agent.name.as_str())
                        })
                        .collect();
                    let work = worked::project(clock, &names, &spent);
                    ctx.insert("work".to_owned(), work);
                }
                Err(error) => eprintln!(
                    "{}: cannot read the work of the agents: {error:#}",
                    crate::NAME
                ),
            }
        }
        if reads.contains(&ReadSource::Apps) {
            let listed = self.0.registry.apps().await.unwrap_or_default();
            let apps = listed.iter().map(
                |app| json!({"id": app.target.app, "title": app.view.title()}),
            );
            ctx.insert("apps".to_owned(), apps.collect());
        }
        if reads.contains(&ReadSource::Connected) {
            let connected = match self.0.env.conversations() {
                Some(conversations) => {
                    conversations.connected().await.unwrap_or_default()
                }
                None => Default::default(),
            };
            let tools = self.0.env.mcp_servers().await;
            ctx.insert(
                "connected".to_owned(),
                json!({
                    "repositories": connected.repositories,
                    "github": connected.github.unwrap_or_default(),
                    "phones": self.0.env.phones(),
                    "tools": tools.map_or(0, |servers| servers.len()),
                }),
            );
        }
        ctx
    }

    /// Assemble full harness context for all `ReadSource` variants (used when
    /// previewing, publishing, or reverting an app whose `reads`
    /// set is only known after evaluating `view`).
    pub(super) async fn full_app_context(&self) -> Map<String, Value> {
        let all = BTreeSet::from([
            ReadSource::Agents,
            ReadSource::Notices,
            ReadSource::Schedules,
            ReadSource::Handoffs,
            ReadSource::Issues,
            ReadSource::Memory,
            ReadSource::Mcp,
            ReadSource::Models,
            ReadSource::Repos,
            ReadSource::Work,
            ReadSource::Apps,
            ReadSource::Connected,
        ]);
        let overview = self.overview_raw().await;
        self.app_context_from_overview(
            &all,
            &overview.agents,
            &overview.handoffs,
        )
        .await
    }

    /// Hydrate any live-subscribed apps in `overview` using `LiveViewCache`.
    /// Never writes to disk; keeps `live_version` stable if the rendered `View`
    /// is identical to the cached view.
    pub(super) async fn hydrate_live_apps(&self, overview: &mut Overview) {
        let needed: BTreeSet<_> = overview
            .apps
            .iter()
            .flat_map(|app| app.view.reads().iter().copied())
            .collect();
        if needed.is_empty() {
            return;
        }
        let shared_ctx = self
            .app_context_from_overview(
                &needed,
                &overview.agents,
                &overview.handoffs,
            )
            .await;
        let today = clock::day(self.0.clock.as_ref(), self.0.clock.now());
        for app in &mut overview.apps {
            let reads = app.view.reads();
            if reads.is_empty() {
                continue;
            }
            let mut slice = Map::new();
            for source in reads {
                let key = read_source_key(*source);
                if let Some(val) = shared_ctx.get(key) {
                    slice.insert(key.to_owned(), val.clone());
                }
            }
            let fingerprint = canonical_digest((
                &app.target.app,
                app.target.version,
                app.installation,
                &today,
                &slice,
            ));
            let cached = self.0.live_views.get(&app.target.app);
            if let Some(entry) = cached.as_ref()
                && entry.data_version == app.target.version
                && entry.fingerprint == fingerprint
            {
                app.target.version = entry.live_version;
                app.view = entry.view.clone();
                continue;
            }
            match self
                .0
                .registry
                .live_render_app(&app.target.app, slice)
                .await
            {
                Ok((code, data_version, rendered)) => {
                    let live_version = match cached.as_ref() {
                        Some(prev)
                            if prev.code == code
                                && prev.data_version == data_version
                                && prev.view == rendered =>
                        {
                            prev.live_version
                        }
                        None if rendered == app.view => data_version,
                        _ => ViewVersion::fresh(),
                    };
                    self.0.live_views.put(
                        app.target.app.clone(),
                        LiveViewEntry {
                            code,
                            data_version,
                            fingerprint,
                            live_version,
                            view: rendered.clone(),
                        },
                    );
                    app.target.version = live_version;
                    app.view = rendered;
                }
                Err(error) => {
                    eprintln!(
                        "{}: live render of app '{}' failed: {error:#}",
                        crate::NAME,
                        app.target.app.as_str()
                    );
                }
            }
        }
    }

    /// Submit an app button press: resolves live cached views, runs pure
    /// `update(...)`, executes validated `AppEffect`s atomically before
    /// committing `data`, and re-renders against post-effect harness state.
    pub(crate) async fn submit_app(
        &self,
        by: Editor,
        via: Option<Hop>,
        submit: Submit,
    ) -> anyhow::Result<(App, Vec<Place>)> {
        let cached = self
            .0
            .live_views
            .get(&submit.target.app)
            .filter(|entry| entry.live_version == submit.target.version);

        let app = self
            .0
            .registry
            .app(&submit.target.app)
            .await?
            .context("Unknown app")?;
        let reads = match cached.as_ref() {
            Some(entry) => entry.view.reads(),
            None => app.view.reads(),
        }
        .clone();

        let pre_ctx = if reads.is_empty() {
            Map::new()
        } else {
            let overview = self.overview_raw().await;
            self.app_context_from_overview(
                &reads,
                &overview.agents,
                &overview.handoffs,
            )
            .await
        };

        let live_override = cached
            .as_ref()
            .map(|entry| (entry.data_version, &entry.view));

        let planned = self
            .0
            .registry
            .plan_submit_app(&submit, by.clone(), live_override, pre_ctx)
            .await?;

        if !planned.effects.is_empty() {
            let pressed = Pressed { app: &app, by, via };
            Box::pin(self.execute_app_effects(pressed, &planned.effects))
                .await?;
        }

        let post_ctx = if reads.is_empty() {
            Map::new()
        } else {
            let overview = self.overview_raw().await;
            self.app_context_from_overview(
                &reads,
                &overview.agents,
                &overview.handoffs,
            )
            .await
        };

        let (app, changed) =
            self.0.registry.finish_submit_app(planned, post_ctx).await?;
        self.0.live_views.invalidate(&app.target.app);
        self.0.env.refresh();
        Ok((app, changed))
    }

    pub(crate) async fn export_app(
        &self,
        export: Export,
    ) -> anyhow::Result<Sheet> {
        let cached = self
            .0
            .live_views
            .get(&export.target.app)
            .filter(|entry| entry.live_version == export.target.version);
        let reads = cached
            .as_ref()
            .map(|e| e.view.reads().clone())
            .unwrap_or_default();
        let ctx = if reads.is_empty() {
            Map::new()
        } else {
            let overview = self.overview_raw().await;
            self.app_context_from_overview(
                &reads,
                &overview.agents,
                &overview.handoffs,
            )
            .await
        };
        let live_override = cached
            .as_ref()
            .map(|entry| (entry.data_version, &entry.view));
        self.0
            .registry
            .export_app_with_ctx(export, live_override, ctx)
            .await
    }

    fn resolve_agent_name(&self, name: &AgentName) -> anyhow::Result<AgentId> {
        self.0
            .roster
            .named(name)
            .map(|profile| profile.id)
            .with_context(|| format!("Unknown agent '{}'", name.as_str()))
    }

    /// The server `tool` belongs to, when the person allowed it for the app.
    /// Otherwise the app shows that it asked.
    async fn app_server(
        &self,
        app: &App,
        tool: &str,
    ) -> anyhow::Result<String> {
        let id = &app.target.app;
        let server = match self.0.env.mcp_servers().await {
            Some(servers) => servers
                .into_iter()
                .filter(|server| {
                    tool.strip_prefix(&mcp_namespace(server))
                        .is_some_and(|rest| rest.starts_with("__"))
                })
                .max_by_key(String::len),
            None => tool
                .strip_prefix("mcp__")
                .and_then(|rest| rest.split_once("__"))
                .map(|(server, _)| server.to_owned()),
        }
        .with_context(|| format!("No MCP server offers {tool}"))?;
        if app.servers.get(&server) != Some(&true) {
            self.registry()
                .want_server(id.clone(), server.clone())
                .await?;
            anyhow::bail!(
                "{} may not use {server} yet. The person allows it in the app.",
                app.view.title()
            );
        }
        Ok(server)
    }

    /// The app acts as itself, whoever pressed the button. All checks come
    /// before the first effect, so a refused press leaves nothing behind.
    async fn execute_app_effects(
        &self,
        Pressed { app, by, via }: Pressed<'_>,
        effects: &[AppEffect],
    ) -> anyhow::Result<()> {
        let id = &app.target.app;
        let mut servers = BTreeSet::new();
        for effect in effects {
            ensure!(
                by == Editor::Person || !effect.needs_person(),
                "Only the person can press this button: it changes what an \
                 agent may do, or speaks for the person"
            );
            if let AppEffect::McpCall { tool, .. } = effect {
                servers.insert(self.app_server(app, tool.as_str()).await?);
            }
        }
        // An agent's press goes on with the chain of messages it is in.
        let hop = match by.agent() {
            Some(id) => {
                Actor { id, via }.forward().map_err(anyhow::Error::msg)?
            }
            None => Hop::FIRST,
        };

        for effect in effects {
            match effect {
                AppEffect::Say { agent, text } if by.agent().is_some() => {
                    self.app_writes(id, hop, agent.as_str(), text.as_str())
                        .await
                        .map_err(anyhow::Error::msg)?;
                }
                AppEffect::Say { agent, text } => {
                    let target = self.resolve_agent_name(agent)?;
                    let (conversations, chat) = self.open_chat(target).await?;
                    conversations
                        .steer(
                            target.scope(),
                            heiko_agent::tool::RunId(chat.into()),
                            heiko_agent::agent::Prompt::new(format!(
                                "From the app {} ({id}):\n\n{}",
                                app.view.title(),
                                text.as_str()
                            )),
                        )
                        .await?;
                }
                AppEffect::Pause { agent } => {
                    let target = self.resolve_agent_name(agent)?;
                    self.act(crate::Act::For {
                        agent: target,
                        operation: AgentAction::Delivery(
                            DeliveryControl::Pause,
                        ),
                    })
                    .await?;
                }
                AppEffect::Resume { agent } => {
                    let target = self.resolve_agent_name(agent)?;
                    self.act(crate::Act::For {
                        agent: target,
                        operation: AgentAction::Delivery(
                            DeliveryControl::Resume,
                        ),
                    })
                    .await?;
                }
                AppEffect::Command {
                    agent,
                    command,
                    args,
                } => {
                    let target = self.resolve_agent_name(agent)?;
                    self.act(crate::Act::For {
                        agent: target,
                        operation: AgentAction::Command {
                            command: command.as_str().to_owned(),
                            args: args.clone(),
                            from: Some(format!("app:{id}")),
                        },
                    })
                    .await?;
                }
                AppEffect::CreateAgent { name, purpose } => {
                    self.create_agent(
                        name.clone(),
                        purpose.clone(),
                        BTreeSet::new(),
                        None,
                    )
                    .await?;
                }
                AppEffect::ConfigureAgent {
                    agent,
                    model,
                    effort,
                    daily_cap,
                } => {
                    let target = self.resolve_agent_name(agent)?;
                    ensure!(
                        model.is_some()
                            || effort.is_some()
                            || daily_cap.is_some(),
                        "configure_agent requires at least one setting"
                    );
                    let model = model.clone();
                    let effort = *effort;
                    let daily_cap = *daily_cap;
                    self.0
                        .roster
                        .update_settings(target, move |settings| {
                            if let Some(m) = model {
                                settings.model = Some(m);
                            }
                            if let Some(e) = effort {
                                settings.effort = e;
                            }
                            if let Some(cap) = daily_cap {
                                settings.daily_cap = cap;
                            }
                        })
                        .await?;
                }
                AppEffect::AllowMore { agent } => {
                    let target = self.resolve_agent_name(agent)?;
                    let since = clock::midnight(
                        self.0.clock.as_ref(),
                        self.0.clock.now(),
                    );
                    let settings = self
                        .0
                        .roster
                        .settings(target)
                        .context("Unknown agent")?;
                    let expected = self
                        .0
                        .store
                        .snapshot(target)
                        .await?
                        .allowance(since, settings.daily_cap);
                    self.act(crate::Act::For {
                        agent: target,
                        operation: AgentAction::AllowMore(expected),
                    })
                    .await?;
                }
                AppEffect::AnswerNotice {
                    agent,
                    notice,
                    answer,
                } => {
                    let target = self.resolve_agent_name(agent)?;
                    self.answer(target, *notice, answer.clone()).await?;
                }
                AppEffect::DismissNotice { agent, notice } => {
                    let target = self.resolve_agent_name(agent)?;
                    self.dismiss(target, *notice).await?;
                }
                AppEffect::Schedule { agent, plan } => {
                    let target = self.resolve_agent_name(agent)?;
                    self.schedule(target, plan.clone())
                        .await
                        .map_err(anyhow::Error::msg)?;
                }
                AppEffect::Unschedule { agent, name } => {
                    let target = self.resolve_agent_name(agent)?;
                    self.unschedule(target, name).await?;
                }
                AppEffect::Notify { text } => {
                    self.app_notes(id, text.as_str()).await?;
                }
                AppEffect::Handoff { to, key, brief } => {
                    self.app_handoff(
                        id.clone(),
                        hop,
                        to.as_str(),
                        key.clone(),
                        brief.clone(),
                    )
                    .await?;
                }
                AppEffect::IssueCreate {
                    owner: of,
                    title,
                    description,
                    criteria,
                } => {
                    let target = self.resolve_agent_name(of)?;
                    let tracker = self
                        .0
                        .env
                        .tracker()
                        .context("Local issue tracker is unavailable")?;
                    let full_desc = if criteria.is_empty() {
                        description.clone()
                    } else {
                        let bullets = criteria
                            .iter()
                            .map(|c| format!("- {c}"))
                            .collect::<Vec<_>>()
                            .join("\n");
                        if description.trim().is_empty() {
                            bullets
                        } else {
                            format!("{description}\n\n{bullets}")
                        }
                    };
                    tracker
                        .create_issue(
                            &target.scope(),
                            title.as_str(),
                            &full_desc,
                        )
                        .await?;
                }
                AppEffect::IssueUpdate {
                    owner: of,
                    issue,
                    status,
                } => {
                    let target = self.resolve_agent_name(of)?;
                    let tracker = self
                        .0
                        .env
                        .tracker()
                        .context("Local issue tracker is unavailable")?;
                    tracker
                        .triage_issue(&target.scope(), issue, status.as_str())
                        .await?;
                }
                AppEffect::MemoryNote { owner: of, text } => {
                    let target = self.resolve_agent_name(of)?;
                    let tracker = self
                        .0
                        .env
                        .tracker()
                        .context("Memory store is unavailable")?;
                    tracker.memory_note(&target.scope(), text.as_str()).await?;
                }
                AppEffect::McpCall { tool, args } => {
                    let access = self.app_access(id, servers.clone()).await?;
                    self.0
                        .env
                        .call_tool(
                            &access,
                            tool.as_str(),
                            args.as_json().clone(),
                        )
                        .await
                        .map_err(anyhow::Error::msg)?;
                }
            }
        }
        Ok(())
    }
}

impl Agents {
    /// The MCP connections of an app, which runs its servers in a folder of
    /// its own.
    async fn app_access(
        &self,
        app: &AppId,
        servers: BTreeSet<String>,
    ) -> anyhow::Result<ServerAccess> {
        let dir = self.0.app_homes.join(app.as_str());
        heiko_ai::files::create_private_dir_async(&dir).await?;
        let sandbox =
            self.0.sandbox.clone().map(|launcher| {
                heiko_ui_plugin::RepoLauncher { dir, launcher }
            });
        Ok(ServerAccess {
            holder: Sender::App(app.clone()),
            servers,
            sandbox,
        })
    }
}

/// A press whose effects are on their way.
struct Pressed<'a> {
    app: &'a App,
    by: Editor,
    via: Option<Hop>,
}

fn read_source_key(source: ReadSource) -> &'static str {
    match source {
        ReadSource::Agents => "agents",
        ReadSource::Notices => "notices",
        ReadSource::Schedules => "schedules",
        ReadSource::Handoffs => "handoffs",
        ReadSource::Issues => "issues",
        ReadSource::Memory => "memory",
        ReadSource::Mcp => "mcp",
        ReadSource::Models => "models",
        ReadSource::Repos => "repos",
        ReadSource::Work => "work",
        ReadSource::Apps => "apps",
        ReadSource::Connected => "connected",
    }
}
