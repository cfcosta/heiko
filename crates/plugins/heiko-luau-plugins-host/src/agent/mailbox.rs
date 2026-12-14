//! Per-run actor/mailbox orchestration, hook execution, and state persistence.

use std::{collections::HashMap, sync::Arc};

use async_trait::async_trait;
use heiko_agent::{plugin::PluginCtx, tool::RunId};
use heiko_ai::message::{AssistantMessage, Message};
use serde_json::{Value, json};

use super::{
    Active,
    Failures,
    Inner,
    LastViews,
    MAX_FAILURES,
    RunState,
    count_failure,
    failed,
    failures_of,
    hooks::hook_name,
    is_off,
    now,
    reach::RunReach,
};
use crate::{
    Record,
    actor::{Actor, Ended},
    mailbox::{Keep, Mailbox},
    runtime::{Context, Hook, NoReach, Outcome, Reach},
};

impl Inner {
    pub(super) fn run_state(
        &self,
        run: &RunId,
    ) -> Arc<std::sync::Mutex<RunState>> {
        self.runs
            .lock()
            .expect("not poisoned")
            .entry(run.clone())
            .or_default()
            .clone()
    }

    /// The versions as last taken.
    pub(super) fn active(&self) -> Arc<Vec<Active>> {
        self.active.lock().expect("not poisoned").clone()
    }

    /// Takes the versions active now.
    pub(super) async fn refresh(&self) {
        let now = Arc::new(self.versions.now().await);
        *self.active.lock().expect("not poisoned") = now;
    }

    /// Plugin `name`'s version now, if it is active.
    pub(super) fn plugin(&self, name: &str) -> Option<Active> {
        self.active()
            .iter()
            .find(|active| active.loaded.declaration.name == name)
            .cloned()
    }

    /// What `active`'s run hooks reach (ADR 0050): the model and the decider,
    /// when its `uses` names them, charged to the run, and the run's
    /// conversation, `transcript`, where the hook has it and `uses`
    /// names it; else nothing.
    /// What `ctx.files` and `ctx.blobs` reach for `active`, with
    /// `uses.files`: its folders, the run's workspace, its package when it
    /// is one of heiko's own, and its blobs in the run's project. A
    /// `repository` folder is the run's home's, and reached in the
    /// project's other repositories too.
    pub(super) fn files_of(
        &self,
        active: &Active,
    ) -> Option<Arc<crate::files::Files>> {
        let uses = &active.loaded.declaration.uses;
        if uses.files.is_empty() {
            return None;
        }
        let name = &active.loaded.declaration.name;
        let blobs = self.blobs.as_ref().zip(self.project_id()).map(
            |(root, project)| crate::files::blobs_dir(root, name, project),
        );
        // The project's repositories: all the host listed of it.
        let repos = self
            .project
            .as_ref()
            .map_or(&[][..], |project| project.repos.as_slice());
        let siblings = repos
            .iter()
            .map(|repo| repo.dir.clone())
            .filter(|dir| Some(dir) != self.repository.as_ref())
            .collect();
        let listed = self
            .dispatch
            .as_ref()
            .map(|dispatch| dispatch.registry.listed())
            .filter(|listed| !listed.is_empty())
            .unwrap_or_else(|| repos.to_vec());
        let files = crate::files::Files::new(
            &uses.files,
            self.workspace.clone(),
            blobs,
        )
        .writing(&uses.writes)
        .with_package(crate::runtime::package_dir(name))
        .with_skills(self.skills.clone())
        .with_home(self.home.clone())
        .with_repository(self.repository.clone())
        .with_siblings(siblings)
        .with_repositories(
            repos
                .iter()
                .map(|repo| (repo.name.clone(), repo.dir.clone()))
                .collect(),
        )
        .with_listed(&listed);
        let files = match &self.data {
            Some(data) => files.with_data(data.clone()),
            None => files,
        };
        let files = match &self.files_changed {
            Some(changed) => files.with_changed(changed.clone()),
            None => files,
        };
        Some(Arc::new(files))
    }

    pub(super) fn reach(
        &self,
        active: &Active,
        ctx: &PluginCtx,
        transcript: Option<&[Message]>,
    ) -> Arc<dyn Reach> {
        self.reach_asking(active, ctx, transcript, None, None)
    }

    /// [`Self::reach`], `infer` asking in the run's own conversation
    /// through `conversation` too, and `ctx.measure` sizing rewrites of
    /// `rewriting` (`rewrite_context`, which holds them), wrapped with
    /// `ctx.files` whenever `uses.files` names folders.
    pub(super) fn reach_asking(
        &self,
        active: &Active,
        ctx: &PluginCtx,
        transcript: Option<&[Message]>,
        conversation: Option<Asks>,
        rewriting: Option<&[Message]>,
    ) -> Arc<dyn Reach> {
        let uses = &active.loaded.declaration.uses;
        let transcript = transcript
            .filter(|_| uses.transcript)
            .map(|transcript| Arc::from(transcript.to_vec()));
        let base: Arc<dyn Reach> = if !uses.infer
            && !uses.decide
            && !uses.archive
            && !uses.chats
            && !uses.agents
            && transcript.is_none()
            && rewriting.is_none()
        {
            Arc::new(NoReach)
        } else {
            Arc::new(RunReach {
                plugin: ctx.clone(),
                decide: self.decide.clone(),
                named: uses.model.clone(),
                run_model: self.run["model"]
                    .as_str()
                    .unwrap_or_default()
                    .into(),
                transcript,
                conversation: conversation.filter(|_| uses.infer),
                rewriting: rewriting
                    .map(|messages| Arc::from(messages.to_vec())),
                archive: self.archive.clone(),
                chats: self.dispatch.as_ref().and_then(|d| d.chats.clone()),
                agents: self
                    .dispatch
                    .as_ref()
                    .and_then(|d| d.registry.agents()),
                place: self.place(),
                listed: self
                    .dispatch
                    .as_ref()
                    .map(|dispatch| dispatch.registry.clone()),
            })
        };
        match self.files_of(active) {
            Some(files) => {
                Arc::new(crate::runtime::WithFiles { reach: base, files })
            }
            None => base,
        }
    }

    /// The id of the run's project: what keys each plugin's store and
    /// blobs.
    pub(super) fn project_id(&self) -> Option<&str> {
        self.run["project"].as_str()
    }

    /// The run's project as a hook reads it (`env.project`): as the host
    /// gave it, else under its id with the repositories the run works in.
    pub(super) fn project_at(&self) -> Option<crate::place::ProjectAt> {
        self.project
            .as_ref()
            .map(crate::place::ProjectAt::from)
            .or_else(|| crate::place::project_of_run(&self.run))
    }

    /// Where the run's hooks start chats when they name no other place:
    /// its project, and its home.
    pub(super) fn place(&self) -> crate::place::Place {
        crate::place::Place::of_run(&self.run, self.project_at())
    }

    fn context(&self, run: &RunId, turn: u32, active: &Active) -> Context {
        let mut info = self.run.clone();
        if let Some(info) = info.as_object_mut() {
            info.insert("id".into(), json!(run.0.as_ref()));
            info.insert("turn".into(), json!(turn));
            // As an action of the run sees them: the run goes on, and
            // whether the decider answers.
            info.insert("live".into(), json!(true));
            info.insert("decide".into(), json!(self.decide.is_some()));
        }
        let name = &active.loaded.declaration.name;
        Context {
            run: info,
            project: self
                .project_at()
                .map_or(Value::Null, |project| project.value()),
            now: now(),
            settings: active.settings.clone(),
            state: Value::Null,
            secrets: self
                .config
                .as_deref()
                .map(|config| crate::runtime::secrets_of(config, name)),
            store: None,
            app_store: None,
            search: None,
            app_search: None,
            job: None,
        }
    }

    /// `active`'s store in the run's project, when it uses one.
    async fn store_of(
        &self,
        active: &Active,
    ) -> Option<crate::runtime::StoreRef> {
        let declaration = &active.loaded.declaration;
        if !declaration.uses.store {
            return None;
        }
        let project = self.project_id()?;
        let stores = self.stores.as_ref()?;
        match stores.of(&declaration.name, project).await {
            Ok(store) => Some(crate::runtime::StoreRef(store)),
            Err(error) => {
                eprintln!("{}'s store in {project}: {error}", declaration.name);
                None
            }
        }
    }

    /// `active`'s store of the whole app (`store::APP`), when it uses one.
    async fn app_store_of(
        &self,
        active: &Active,
    ) -> Option<crate::runtime::StoreRef> {
        let declaration = &active.loaded.declaration;
        if !declaration.uses.store {
            return None;
        }
        let stores = self.stores.as_ref()?;
        match stores.of(&declaration.name, crate::store::APP).await {
            Ok(store) => Some(crate::runtime::StoreRef(store)),
            Err(error) => {
                eprintln!("{}'s app store: {error}", declaration.name);
                None
            }
        }
    }

    /// `active`'s full-text search index in the run's project, when it uses one.
    fn search_of(&self, active: &Active) -> Option<crate::runtime::SearchRef> {
        let declaration = &active.loaded.declaration;
        if !declaration.uses.search {
            return None;
        }
        let project = self.project_id()?;
        let searches = self.searches.as_ref()?;
        match searches.of(&declaration.name, project) {
            Ok(index) => Some(crate::runtime::SearchRef(index)),
            Err(error) => {
                eprintln!(
                    "{}'s search index in {project}: {error}",
                    declaration.name
                );
                None
            }
        }
    }

    /// `active`'s app-wide full-text search index (`store::APP`), when it uses one.
    fn app_search_of(
        &self,
        active: &Active,
    ) -> Option<crate::runtime::SearchRef> {
        let declaration = &active.loaded.declaration;
        if !declaration.uses.search {
            return None;
        }
        let searches = self.searches.as_ref()?;
        match searches.of(&declaration.name, crate::store::APP) {
            Ok(index) => Some(crate::runtime::SearchRef(index)),
            Err(error) => {
                eprintln!("{}'s app search index: {error}", declaration.name);
                None
            }
        }
    }

    pub(super) fn off(&self, failures: &Failures, name: &str) -> bool {
        is_off(failures, name)
    }
}

impl Inner {
    /// Calls `hook` of `active`, keeping `shared` unlocked while stores,
    /// VM initialization, hooks, and failure publishing run.
    pub(super) async fn call_unlocked(
        &self,
        active: &Active,
        hook: Hook,
        input: Value,
        shared: &std::sync::Mutex<RunState>,
        ctx: &PluginCtx,
        reach: Arc<dyn Reach>,
    ) -> Option<Value> {
        let (ready, failures) = self
            .ready_hook(active, &hook, input, shared, ctx, reach, None)
            .await?;
        let outcome = ready.run(active, &hook).await;
        self.apply(active, &hook, outcome, &failures, ctx).await
    }

    /// `hook` of `active` made ready to run, from what it needs of the
    /// run's state: `None` when its plugin is off or has no such hook.
    /// For a tool's `call`, the call's id is `ctx.run.call`.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn ready_hook(
        &self,
        active: &Active,
        hook: &Hook,
        input: Value,
        shared: &std::sync::Mutex<RunState>,
        ctx: &PluginCtx,
        reach: Arc<dyn Reach>,
        call: Option<&str>,
    ) -> Option<(ReadyHook, Failures)> {
        if !hook.declared_in(&active.loaded.declaration) {
            return None;
        }
        let name = &active.loaded.declaration.name;
        let (failures, turn) = {
            let state = shared.lock().expect("not poisoned");
            if self.off(&state.failures, name) {
                return None;
            }
            (
                state.failures.clone(),
                state.live_turn.load(std::sync::atomic::Ordering::Relaxed),
            )
        };
        let mut context = self.context(&ctx.run, turn, active);
        context.store = self.store_of(active).await;
        context.app_store = self.app_store_of(active).await;
        context.search = self.search_of(active);
        context.app_search = self.app_search_of(active);
        if let (Some(call), Some(run)) = (call, context.run.as_object_mut()) {
            run.insert("call".into(), json!(call));
        }
        let started = std::time::Instant::now();
        let mailbox = match self.mailbox(active, shared, ctx).await {
            Ok(mailbox) => mailbox,
            Err(error) => {
                return Some((
                    ReadyHook::Failed(failed_outcome(error, started)),
                    failures,
                ));
            }
        };
        let models = self
            .dispatch
            .as_ref()
            .map_or_else(crate::runtime::plan_models, |dispatch| {
                dispatch.registry.models_env()
            });
        let env = context.env(models);
        let limit = hook.limit_for(&active.loaded.declaration);
        if hook.draws() {
            let input = (!matches!(hook, Hook::View)).then_some(input);
            return Some((
                ReadyHook::Draw {
                    mailbox,
                    input,
                    env,
                    limit,
                    started,
                },
                failures,
            ));
        }
        // `run_end` runs however the run ended, stopped by the person
        // too: what it lets go of goes, the run's cancel or not; an
        // action called in the run carries out what the person did.
        let cancel = match hook {
            Hook::RunEnd | Hook::Action(_) => {
                tokio_util::sync::CancellationToken::new()
            }
            _ => ctx.cancel.child_token(),
        };
        let executor = Box::new(crate::runtime::Executor::new(
            &active.loaded,
            &context,
            reach,
        ));
        // What `start` leaves shows after the message the run started on,
        // in history as live.
        let place = matches!(hook, Hook::Start)
            .then_some(heiko_ui_plugin::PLACE_MESSAGE);
        Some((
            ReadyHook::Call {
                mailbox,
                input,
                env,
                executor,
                limit,
                cancel,
                place,
                started,
            },
            failures,
        ))
    }

    /// `active`'s mailbox in the run, made from the model the run
    /// inherits the first time, and again on a new version of the plugin
    /// once no hook of it is under way.
    async fn mailbox(
        &self,
        active: &Active,
        shared: &std::sync::Mutex<RunState>,
        ctx: &PluginCtx,
    ) -> Result<Arc<Mailbox>, String> {
        let name = active.loaded.declaration.name.clone();
        enum Lookup {
            Hit(Arc<Mailbox>),
            Reload {
                existing: Arc<Mailbox>,
                journal: Option<heiko_luau_plugins::Journal>,
                failures: Failures,
                last_views: LastViews,
                live_turn: Arc<std::sync::atomic::AtomicU32>,
            },
            Cold {
                model: Value,
                journal: Option<heiko_luau_plugins::Journal>,
                failures: Failures,
                last_views: LastViews,
                live_turn: Arc<std::sync::atomic::AtomicU32>,
            },
        }
        let lookup = {
            let mut state = shared.lock().expect("not poisoned");
            match state.mailboxes.get(&name) {
                Some((digest, mailbox)) if *digest == active.loaded.digest => {
                    Lookup::Hit(mailbox.clone())
                }
                Some((_, mailbox)) => Lookup::Reload {
                    existing: mailbox.clone(),
                    journal: state.journals.remove(&name),
                    failures: state.failures.clone(),
                    last_views: state.last_views.clone(),
                    live_turn: state.live_turn.clone(),
                },
                None => Lookup::Cold {
                    model: state
                        .models
                        .get(&name)
                        .cloned()
                        .unwrap_or_else(|| json!({})),
                    journal: state.journals.remove(&name),
                    failures: state.failures.clone(),
                    last_views: state.last_views.clone(),
                    live_turn: state.live_turn.clone(),
                },
            }
        };
        let (model, journal, failures, last_views, live_turn) = match lookup {
            Lookup::Hit(mailbox) => return Ok(mailbox),
            Lookup::Reload {
                existing,
                journal,
                failures,
                last_views,
                live_turn,
            } => {
                if !existing.waiting().await?.is_empty() {
                    return Ok(existing);
                }
                let model = existing.model().await?;
                (model, journal, failures, last_views, live_turn)
            }
            Lookup::Cold {
                model,
                journal,
                failures,
                last_views,
                live_turn,
            } => (model, journal, failures, last_views, live_turn),
        };
        // A journal left open is taken again by the version that kept it;
        // another starts from the run's last model, and closes it.
        let (replay, model) = match journal {
            Some(journal) if journal.digest == active.loaded.digest => {
                let model = journal.model.clone();
                (Some(journal), model)
            }
            Some(_) => {
                ctx.publish(&Record::Quiet {
                    plugin: name.clone(),
                })
                .await;
                (None, model)
            }
            None => (None, model),
        };
        // Making a VM loads the plugin's modules, and a replay takes its
        // steps again: both on a thread that may block (ADR 0028).
        let actor = {
            let modules = active.loaded.modules.clone();
            let (model, name) = (model.clone(), name.clone());
            tokio::task::spawn_blocking(move || {
                Actor::new(&modules, "plugin", &model)
                    .map(|actor| actor.named(&name))
            })
            .await
            .map_err(|error| format!("the plugin's VM stopped: {error}"))??
        };
        let mailbox = self
            .build_mailbox(
                active, actor, model, replay, failures, last_views, live_turn,
                ctx,
            )
            .await?;
        let mut state = shared.lock().expect("not poisoned");
        if let Some((digest, existing)) = state.mailboxes.get(&name)
            && *digest == active.loaded.digest
        {
            return Ok(existing.clone());
        }
        state
            .mailboxes
            .insert(name, (active.loaded.digest.clone(), mailbox.clone()));
        Ok(mailbox)
    }

    /// Pre-constructs missing `Actor` VMs for `actives` concurrently outside
    /// `shared`'s lock so cold run startup runs Luau VM initialization across
    /// worker threads instead of serially under the run-state mutex.
    pub(super) async fn warm_mailboxes(
        &self,
        actives: &[Active],
        shared: &std::sync::Mutex<RunState>,
        ctx: &PluginCtx,
    ) {
        let (to_build, failures, last_views, live_turn): (
            Vec<(Active, Value)>,
            Failures,
            LastViews,
            Arc<std::sync::atomic::AtomicU32>,
        ) = {
            let state = shared.lock().expect("not poisoned");
            let list = actives
                .iter()
                .filter_map(|active| {
                    let name = &active.loaded.declaration.name;
                    let hooks = &active.loaded.declaration.hooks;
                    if self.off(&state.failures, name)
                        || (!hooks.view && !hooks.start)
                        || state.mailboxes.contains_key(name)
                        || state.journals.contains_key(name)
                    {
                        return None;
                    }
                    let model = state
                        .models
                        .get(name)
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    Some((active.clone(), model))
                })
                .collect();
            (
                list,
                state.failures.clone(),
                state.last_views.clone(),
                state.live_turn.clone(),
            )
        };
        if to_build.is_empty() {
            return;
        }
        let built = futures_util::future::join_all(to_build.into_iter().map(
            |(active, model)| async move {
                let modules = active.loaded.modules.clone();
                let name = active.loaded.declaration.name.clone();
                let built_model = model.clone();
                let actor = tokio::task::spawn_blocking(move || {
                    Actor::new(&modules, "plugin", &built_model)
                        .map(|actor| actor.named(&name))
                })
                .await
                .map_err(|error| format!("the plugin's VM stopped: {error}"))
                .and_then(|res| res);
                (active, model, actor)
            },
        ))
        .await;
        let mut ready = Vec::with_capacity(built.len());
        for (active, model, actor) in built {
            let Ok(actor) = actor else {
                // Leave failed plugins out so the subsequent deterministic
                // hook path surfaces and counts the error in order.
                continue;
            };
            let mailbox = self.wrap_mailbox(
                &active,
                actor,
                model,
                failures.clone(),
                last_views.clone(),
                live_turn.clone(),
                ctx,
            );
            ready.push((active, mailbox));
        }
        let mut state = shared.lock().expect("not poisoned");
        for (active, mailbox) in ready {
            let name = active.loaded.declaration.name.clone();
            if state.mailboxes.contains_key(&name)
                || state.journals.contains_key(&name)
            {
                continue;
            }
            if let Some(dispatch) = &self.dispatch {
                dispatch.registry.hold_live(&ctx.run.0, &name, &mailbox);
            }
            state
                .mailboxes
                .insert(name, (active.loaded.digest.clone(), mailbox));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn make_keep(
        active: &Active,
        model: Value,
        open: bool,
        failures: Failures,
        last_views: LastViews,
        ctx: &PluginCtx,
    ) -> Arc<RunKeep> {
        Arc::new(RunKeep {
            ctx: ctx.clone(),
            plugin: active.loaded.declaration.name.clone(),
            failures,
            last_views,
            digest: active.loaded.digest.clone(),
            journal: std::sync::Mutex::new(JournalKept {
                quiet: model,
                open,
                pending: Vec::new(),
            }),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn wrap_mailbox(
        &self,
        active: &Active,
        actor: Actor,
        model: Value,
        failures: Failures,
        last_views: LastViews,
        live_turn: Arc<std::sync::atomic::AtomicU32>,
        ctx: &PluginCtx,
    ) -> Arc<Mailbox> {
        let keep =
            Self::make_keep(active, model, false, failures, last_views, ctx);
        let mailbox = self.attach_view_drawer(
            Mailbox::new(actor, keep),
            active,
            live_turn,
            ctx,
        );
        Arc::new(mailbox)
    }

    fn attach_view_drawer(
        &self,
        mut mailbox: Mailbox,
        active: &Active,
        live_turn: Arc<std::sync::atomic::AtomicU32>,
        ctx: &PluginCtx,
    ) -> Mailbox {
        if active.loaded.declaration.hooks.view {
            let mut run_base = match &self.run {
                Value::Object(fields) => fields.clone(),
                _ => serde_json::Map::new(),
            };
            run_base.insert("id".into(), json!(ctx.run.0));
            run_base.insert("decide".into(), json!(self.decide.is_some()));
            let project = self.project_at().map(|project| project.value());
            let active_ref = self.active.clone();
            let plugin_name = active.loaded.declaration.name.clone();
            let fallback_settings = active.settings.clone();
            let registry = self
                .dispatch
                .as_ref()
                .map(|dispatch| dispatch.registry.clone());
            mailbox = mailbox.drawing(Hook::View.path(), move || {
                let mut run = run_base.clone();
                run.insert(
                    "turn".into(),
                    json!(live_turn.load(std::sync::atomic::Ordering::Relaxed)),
                );
                let settings = active_ref
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .find(|item| item.loaded.declaration.name == plugin_name)
                    .map(|item| item.settings.clone())
                    .unwrap_or_else(|| fallback_settings.clone());
                let models = registry.as_ref().map_or_else(
                    crate::runtime::plan_models,
                    crate::registry::Registry::models_env,
                );
                let mut env = json!({
                    "run": Value::Object(run),
                    "now": now(),
                    "settings": settings,
                    "models": models,
                });
                if let Some(project) = &project {
                    env["project"] = project.clone();
                }
                env
            });
        }
        mailbox
    }

    #[allow(clippy::too_many_arguments)]
    async fn build_mailbox(
        &self,
        active: &Active,
        actor: Actor,
        model: Value,
        replay: Option<heiko_luau_plugins::Journal>,
        failures: Failures,
        last_views: LastViews,
        live_turn: Arc<std::sync::atomic::AtomicU32>,
        ctx: &PluginCtx,
    ) -> Result<Arc<Mailbox>, String> {
        let name = active.loaded.declaration.name.clone();
        let keep = Self::make_keep(
            active,
            model,
            replay.is_some(),
            failures,
            last_views,
            ctx,
        );
        let mailbox = match &replay {
            Some(journal) => {
                let messages: Vec<crate::actor::Message> = journal
                    .messages
                    .iter()
                    .filter_map(|message| {
                        serde_json::from_value(message.clone()).ok()
                    })
                    .collect();
                tokio::task::spawn_blocking(move || {
                    Mailbox::replayed(actor, &messages, keep, RESUME_LIMIT)
                })
                .await
                .map_err(|error| {
                    format!("the plugin's VM stopped: {error}")
                })??
            }
            None => Mailbox::new(actor, keep),
        };
        let turn = live_turn.load(std::sync::atomic::Ordering::Relaxed);
        let mailbox =
            Arc::new(self.attach_view_drawer(mailbox, active, live_turn, ctx));
        if let Some(dispatch) = &self.dispatch {
            dispatch.registry.hold_live(&ctx.run.0, &name, &mailbox);
        }
        // The hooks the journal had under way go on, each awaiting what
        // it awaited: what answers them now, they take.
        if replay.is_some() {
            let mut context = self.context(&ctx.run, turn, active);
            context.store = self.store_of(active).await;
            context.app_store = self.app_store_of(active).await;
            context.search = self.search_of(active);
            context.app_search = self.app_search_of(active);
            for id in mailbox.waiting().await?.into_keys() {
                let executor = crate::runtime::Executor::new(
                    &active.loaded,
                    &context,
                    self.reach(active, ctx, None),
                );
                let mailbox = mailbox.clone();
                let cancel = ctx.cancel.child_token();
                let plugin_name = name.clone();
                tokio::spawn(async move {
                    if let crate::actor::Ended::Error { error } = mailbox
                        .resume(&id, &executor, RESUME_LIMIT, &cancel)
                        .await
                    {
                        eprintln!(
                            "heiko-luau-plugins: resumed hook {id} of {plugin_name} failed: {error}"
                        );
                    }
                });
            }
        }
        Ok(mailbox)
    }

    /// What a hook did, done: its failure counted, or its answer given.
    /// Its steps kept their model, log and view as they went.
    pub(super) async fn apply(
        &self,
        active: &Active,
        hook: &Hook,
        outcome: Outcome,
        failures: &Failures,
        ctx: &PluginCtx,
    ) -> Option<Value> {
        let plugin = active.loaded.declaration.name.clone();
        if let Some(error) = outcome.error {
            failed(failures, ctx, plugin, hook_name(hook), error).await;
            return None;
        }
        Some(outcome.value)
    }

    /// Draws initial views for all `actives` concurrently while preserving
    /// deterministic plugin order for failure handling and emitted records.
    pub(super) async fn draw_initial_views(
        &self,
        actives: &[Active],
        shared: &std::sync::Mutex<RunState>,
        ctx: &PluginCtx,
        drawn: &mut HashMap<String, String>,
    ) -> Vec<Value> {
        let last_views =
            shared.lock().expect("not poisoned").last_views.clone();
        let mut prepared = Vec::with_capacity(actives.len());
        for active in actives {
            let name = active.loaded.declaration.name.clone();
            drawn.insert(name, active.loaded.digest.clone());
            if let Some((ready, failures)) = self
                .ready_hook(
                    active,
                    &Hook::View,
                    Value::Null,
                    shared,
                    ctx,
                    Arc::new(NoReach),
                    None,
                )
                .await
            {
                prepared.push((active, ready, failures));
            }
        }
        let outcomes =
            futures_util::future::join_all(prepared.into_iter().map(
                |(active, ready, failures)| async move {
                    let outcome = ready.run(active, &Hook::View).await;
                    (active, outcome, failures)
                },
            ))
            .await;
        let mut records = Vec::new();
        for (active, outcome, failures) in outcomes {
            let Some(view) = self
                .apply(active, &Hook::View, outcome, &failures, ctx)
                .await
            else {
                continue;
            };
            let name = active.loaded.declaration.name.clone();
            if should_publish_view(&last_views, &name, &view) {
                records.push(record_body(
                    &Record::View { plugin: name, view },
                    None,
                ));
            }
        }
        records
    }

    /// Draws `active`'s view from its state, returning a serialized record
    /// ready to publish if the view is non-empty or changed from the last
    /// published view; keeps `shared` unlocked while the VM draws.
    pub(super) async fn draw_record_unlocked(
        &self,
        active: &Active,
        shared: &std::sync::Mutex<RunState>,
        ctx: &PluginCtx,
        place: Option<&str>,
    ) -> Option<Value> {
        let (ready, failures) = self
            .ready_hook(
                active,
                &Hook::View,
                Value::Null,
                shared,
                ctx,
                Arc::new(NoReach),
                None,
            )
            .await?;
        let last_views =
            shared.lock().expect("not poisoned").last_views.clone();
        let outcome = ready.run(active, &Hook::View).await;
        let name = active.loaded.declaration.name.clone();
        let view = self
            .apply(active, &Hook::View, outcome, &failures, ctx)
            .await?;
        if !should_publish_view(&last_views, &name, &view) {
            return None;
        }
        Some(record_body(&Record::View { plugin: name, view }, place))
    }

    /// Draws `active`'s view from its state and publishes it, at
    /// `place` in history ([`heiko_ui_plugin::PLACE`]), keeping `shared`
    /// unlocked while the VM draws.
    pub(super) async fn draw_unlocked(
        &self,
        active: &Active,
        shared: &std::sync::Mutex<RunState>,
        ctx: &PluginCtx,
        place: Option<&str>,
    ) {
        if let Some(body) =
            self.draw_record_unlocked(active, shared, ctx, place).await
        {
            ctx.publish_all(&[body]).await;
        }
    }
}

/// A hook that failed with `error`: raised by the plugin unless it ran
/// out of time or was cancelled.
fn failed_outcome(error: String, started: std::time::Instant) -> Outcome {
    let raised = !(error.contains("it ran past its")
        || error.contains("it was cancelled"));
    Outcome {
        value: Value::Null,
        state: Value::Null,
        logs: Vec::new(),
        error: Some(error),
        raised,
        wall: started.elapsed(),
    }
}

/// A hook ready to run on its plugin's mailbox, needing nothing of the
/// run's state: what runs it may let the state go meanwhile, as the
/// mailbox still takes the plugin's steps one at a time.
pub(super) enum ReadyHook {
    /// It failed before it could start.
    Failed(Outcome),
    /// A drawing, which reads a frozen copy of the model, waiting on
    /// nothing.
    Draw {
        mailbox: Arc<Mailbox>,
        input: Option<Value>,
        env: Value,
        limit: std::time::Duration,
        started: std::time::Instant,
    },
    Call {
        mailbox: Arc<Mailbox>,
        input: Value,
        env: Value,
        executor: Box<crate::runtime::Executor>,
        limit: std::time::Duration,
        cancel: tokio_util::sync::CancellationToken,
        place: Option<&'static str>,
        started: std::time::Instant,
    },
}

impl ReadyHook {
    /// Runs it, its time kept under `active`'s name and `hook`'s
    /// (`heiko-perf`).
    pub(super) async fn run(self, active: &Active, hook: &Hook) -> Outcome {
        let outcome = match self {
            Self::Failed(outcome) => outcome,
            Self::Draw {
                mailbox,
                input,
                env,
                limit,
                started,
            } => match mailbox
                .draw(&hook.path(), input.as_ref(), &env, limit)
                .await
            {
                Ok(value) => Outcome {
                    value,
                    state: Value::Null,
                    logs: Vec::new(),
                    error: None,
                    raised: false,
                    wall: started.elapsed(),
                },
                Err(error) => failed_outcome(error, started),
            },
            Self::Call {
                mailbox,
                input,
                env,
                executor,
                limit,
                cancel,
                place,
                started,
            } => match mailbox
                .call(hook.path(), input, env, &executor, limit, &cancel, place)
                .await
            {
                Ended::Value { value } => Outcome {
                    value,
                    state: Value::Null,
                    logs: Vec::new(),
                    error: None,
                    raised: false,
                    wall: started.elapsed(),
                },
                Ended::Error { error } => failed_outcome(error, started),
            },
        };
        // A tool's name is the model's to pick: its hook is `tool`.
        let path = hook.path();
        let name = path.first().map_or("hook", String::as_str);
        heiko_perf::record(
            "hook",
            &format!("{} {name}", active.loaded.declaration.name),
            outcome.wall,
        );
        outcome
    }
}

/// What a plugin's mailbox in a run keeps: each step's log, its model when
/// it changed and the view drawn from it, with the run's records.
struct RunKeep {
    ctx: PluginCtx,
    plugin: String,
    /// The run's count of failed hooks: a view that fails counts, and a
    /// plugin that is off is not drawn.
    failures: Failures,
    /// Latest published view per plugin, to skip empty/unchanged view writes.
    last_views: LastViews,
    /// The version its actor runs, which its journal names.
    digest: String,
    journal: std::sync::Mutex<JournalKept>,
}

/// What a run keeps of a mailbox's journal: the model when no hook last
/// awaited, whether its journal is open in the run's records, and the
/// messages taken since it was last quiet, kept only once a hook awaits.
struct JournalKept {
    quiet: Value,
    open: bool,
    pending: Vec<crate::actor::Message>,
}

/// Whether `view` carries nothing to show (`null` or `{}`).
fn is_empty_view(view: &Value) -> bool {
    view.is_null() || view.as_object().is_some_and(|map| map.is_empty())
}

/// Returns `true` and records `view` if it differs from what was last
/// published for `plugin` (treating an omitted view as empty).
fn should_publish_view(
    last_views: &LastViews,
    plugin: &str,
    view: &Value,
) -> bool {
    let mut last = last_views.lock().unwrap_or_else(|e| e.into_inner());
    match last.get(plugin) {
        Some(prev) if prev == view => false,
        Some(prev) if is_empty_view(prev) && is_empty_view(view) => false,
        None if is_empty_view(view) => false,
        _ => {
            last.insert(plugin.to_owned(), view.clone());
            true
        }
    }
}

/// Serializes `record` as a JSON value, placed at `place` when given.
fn record_body(record: &Record, place: Option<&str>) -> Value {
    match place {
        Some(place) => {
            serde_json::to_value(heiko_ui_plugin::placed(record, place))
                .unwrap_or_default()
        }
        None => serde_json::to_value(record).unwrap_or_default(),
    }
}

/// How long a step of a hook taken again from its journal may run.
const RESUME_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

impl JournalKept {
    fn close(&mut self, model: Value) -> bool {
        self.quiet = model;
        self.pending.clear();
        std::mem::replace(&mut self.open, false)
    }
}

#[async_trait]
impl Keep for RunKeep {
    async fn taken(&self, message: &crate::actor::Message) {
        self.journal
            .lock()
            .expect("not poisoned")
            .pending
            .push(message.clone());
    }

    async fn quiet(&self, model: &Value) {
        let closes = self
            .journal
            .lock()
            .expect("not poisoned")
            .close(model.clone());
        if closes {
            self.ctx
                .publish(&Record::Quiet {
                    plugin: self.plugin.clone(),
                })
                .await;
        }
    }

    async fn finish_step(
        &self,
        step: &crate::actor::Step,
        drawn: Option<Result<Value, String>>,
        place: Option<&str>,
        quiet: bool,
    ) {
        let plugin = || self.plugin.clone();
        let mut batch = Vec::new();
        if !step.logs.is_empty() {
            batch.push(record_body(
                &Record::Log {
                    plugin: plugin(),
                    lines: step.logs.clone(),
                },
                None,
            ));
        }
        if step.changed {
            batch.push(record_body(
                &Record::State {
                    plugin: plugin(),
                    state: step.model.clone(),
                },
                place,
            ));
            match drawn {
                Some(Ok(view)) => {
                    if should_publish_view(
                        &self.last_views,
                        &self.plugin,
                        &view,
                    ) {
                        batch.push(record_body(
                            &Record::View {
                                plugin: plugin(),
                                view,
                            },
                            place,
                        ));
                    }
                }
                Some(Err(error)) => {
                    let turned_off =
                        count_failure(&self.failures, &self.plugin);
                    batch.push(record_body(
                        &Record::Error {
                            plugin: plugin(),
                            hook: "view".into(),
                            error,
                        },
                        None,
                    ));
                    if turned_off {
                        batch.push(record_body(
                            &Record::Off {
                                plugin: plugin(),
                                why: format!(
                                    "{MAX_FAILURES} of its hooks failed in this run"
                                ),
                            },
                            None,
                        ));
                    }
                }
                None => {}
            }
        }
        if quiet {
            let closes = self
                .journal
                .lock()
                .expect("not poisoned")
                .close(step.model.clone());
            if closes {
                batch.push(record_body(
                    &Record::Quiet { plugin: plugin() },
                    None,
                ));
            }
        } else {
            let durable =
                step.waits.values().any(crate::mailbox::needs_journal);
            let flush = {
                let mut journal = self.journal.lock().expect("not poisoned");
                if journal.open || durable {
                    let opens = (!journal.open).then(|| journal.quiet.clone());
                    journal.open = true;
                    Some((opens, std::mem::take(&mut journal.pending)))
                } else {
                    None
                }
            };
            if let Some((opens, taken)) = flush {
                if let Some(model) = opens {
                    batch.push(record_body(
                        &Record::Checkpoint {
                            plugin: plugin(),
                            model,
                            digest: self.digest.clone(),
                        },
                        None,
                    ));
                }
                for message in taken {
                    batch.push(record_body(
                        &Record::Taken {
                            plugin: plugin(),
                            message: serde_json::to_value(&message)
                                .unwrap_or_default(),
                        },
                        None,
                    ));
                }
            }
        }
        self.ctx.publish_all(&batch).await;
    }

    fn draws(&self) -> bool {
        failures_of(&self.failures, &self.plugin) < MAX_FAILURES
    }

    async fn not_given(&self, why: &str) {
        self.ctx
            .publish(&Record::Error {
                plugin: self.plugin.clone(),
                hook: "commands".into(),
                error: why.to_owned(),
            })
            .await;
    }
}

/// What a hook asks in the run's own conversation: how many of its
/// messages go first, the message after them, and where the answer goes.
pub(super) type Ask = (
    usize,
    Message,
    tokio::sync::oneshot::Sender<Result<AssistantMessage, String>>,
);

/// Where a hook sends what it asks in the run's conversation.
pub(super) type Asks = tokio::sync::mpsc::Sender<Ask>;

/// Runs `hook`, asking in `conversation` what it asks there meanwhile,
/// one at a time, slicing from `transcript` (which advances as
/// `Trigger::Overflow` cascades across rewriters).
pub(super) async fn in_conversation<F: std::future::Future>(
    hook: F,
    asked: &mut tokio::sync::mpsc::Receiver<Ask>,
    transcript: &[Message],
    conversation: &dyn heiko_agent::plugin::Conversation,
    ctx: &PluginCtx,
) -> F::Output {
    tokio::pin!(hook);
    loop {
        tokio::select! {
            biased;
            output = &mut hook => return output,
            Some((first, message, reply)) = asked.recv() => {
                let first = first.min(transcript.len());
                let mut input = transcript[..first].to_vec();
                input.push(message);
                let answer = conversation
                    .ask(&input, ctx)
                    .await
                    .map_err(|error| error.to_string());
                let _ = reply.send(answer);
            }
        }
    }
}
