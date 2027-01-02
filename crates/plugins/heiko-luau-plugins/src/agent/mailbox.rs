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
    recovery::Session,
};
use crate::{
    Record,
    actor::{HookError, HookResult},
    mailbox::{Keep, Mailbox},
    runtime::{Context, Hook, NoReach, Reach},
};

impl Inner {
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
    /// is one of heiko's own, and its blobs in the run's owner. A
    /// `repository` folder is granted only for the active checkout.
    pub(super) fn files_of(
        &self,
        active: &Active,
    ) -> Option<Arc<crate::files::Files>> {
        let declaration = &active.loaded.declaration;
        let files = crate::files::Files::for_declaration(
            declaration,
            &self.bindings.folders,
            Some(self.chat.owner.id()),
        )?;
        #[cfg(unix)]
        if let Some(home) = self.agent_folder(active) {
            return Some(Arc::new(files.with_agent_home(
                declaration,
                home,
                !self.chat.owner.is_assigned(),
            )));
        }
        Some(Arc::new(files))
    }

    /// The folder of the run's agent, for one of heiko's own plugins.
    #[cfg(unix)]
    fn agent_folder(&self, active: &Active) -> Option<std::path::PathBuf> {
        if let Some(folder) = &self.bindings.folders.agent {
            return Some(folder.clone());
        }
        let registry = &self.bindings.dispatch.as_ref()?.registry;
        if !registry.is_bundled(active) {
            return None;
        }
        registry.agents()?.home(self.chat.owner.actor().id)
    }

    pub(super) fn reach(
        &self,
        active: &Active,
        ctx: &PluginCtx,
        transcript: Option<&[Message]>,
    ) -> Arc<dyn Reach> {
        self.reach_asking(active, ctx, transcript, None)
    }

    /// [`Self::reach`], `infer` asking in the run's own conversation
    /// through `conversation` too, wrapped with `ctx.files` whenever
    /// `uses.files` names folders.
    pub(super) fn reach_asking(
        &self,
        active: &Active,
        ctx: &PluginCtx,
        transcript: Option<&[Message]>,
        conversation: Option<Asks>,
    ) -> Arc<dyn Reach> {
        let uses = &active.loaded.declaration.uses;
        let transcript = transcript
            .filter(|_| uses.transcript)
            .map(|transcript| Arc::from(transcript.to_vec()));
        let base: Arc<dyn Reach> = if !uses.infer
            && !uses.decide
            && !uses.chats
            && !uses.agents
            && transcript.is_none()
        {
            Arc::new(NoReach)
        } else {
            Arc::new(self.run_reach(active, ctx, transcript, conversation))
        };
        match self.files_of(active) {
            Some(files) => {
                Arc::new(crate::runtime::WithFiles { reach: base, files })
            }
            None => base,
        }
    }

    /// Tools and lifecycle hooks share the same model policy and host
    /// authority. Only a hook can attach a transcript or a continuation.
    pub(super) fn run_reach(
        &self,
        active: &Active,
        ctx: &PluginCtx,
        transcript: Option<Arc<[Message]>>,
        conversation: Option<Asks>,
    ) -> RunReach {
        let declaration = &active.loaded.declaration;
        RunReach {
            plugin_name: declaration.name.clone(),
            plugin: ctx.clone(),
            decide: self.bindings.decide.clone(),
            named: declaration.uses.model.clone(),
            run_model: self.chat.model.clone(),
            transcript,
            conversation: conversation.filter(|_| declaration.uses.infer),
            dispatch: self.bindings.dispatch.clone(),
            place: self.chat.place(),
        }
    }

    async fn context(
        &self,
        run: &RunId,
        turn: u32,
        active: &Active,
        call: Option<&str>,
    ) -> Context {
        let name = &active.loaded.declaration.name;
        Context {
            site: self.chat.site(run, turn, call),
            decide: self.bindings.decide.is_some(),
            now: now(),
            settings: active.settings.clone(),
            secrets: self
                .config
                .as_deref()
                .map(|config| crate::runtime::secrets_of(config, name)),
            github: self.bindings.github.clone(),
            ..Default::default()
        }
        .with_data(
            &active.loaded.declaration,
            self.bindings.stores.as_deref(),
            self.bindings.searches.as_deref(),
        )
        .await
    }

    pub(super) fn hooks<'a>(
        &'a self,
        active: &'a Active,
        shared: &'a RunState,
        ctx: &'a PluginCtx,
    ) -> Hooks<'a> {
        Hooks {
            host: self,
            active,
            shared,
            ctx,
        }
    }

    async fn mailbox(
        &self,
        active: &Active,
        shared: &RunState,
        ctx: &PluginCtx,
    ) -> Result<Arc<Mailbox>, String> {
        let name = active.loaded.declaration.name.clone();
        let local = shared.slot(&name);
        let mut session = local.lock().await;
        if let Session::Live { digest, mailbox } = &*session
            && *digest == active.loaded.digest
        {
            return Ok(mailbox.clone());
        }

        let registry = match &self.bindings.dispatch {
            Some(dispatch) => {
                Some(dispatch.registry.slot(&ctx.run, &name).await)
            }
            None => None,
        };
        let (model, replay) = match &*session {
            Session::Live { mailbox, .. } => {
                if !mailbox.waiting().await?.is_empty() {
                    return Ok(mailbox.clone());
                }
                (mailbox.model().await?, None)
            }
            Session::Pending(saved) => {
                let replay = saved
                    .journal
                    .as_ref()
                    .filter(|journal| journal.digest == active.loaded.digest);
                if let Some(journal) = replay {
                    (journal.model.clone(), Some(journal.messages()?))
                } else {
                    if saved.journal.is_some() {
                        ctx.publish(&Record::Quiet {
                            plugin: name.clone(),
                        })
                        .await;
                    }
                    let fresh = if registry.is_some()
                        && !active.loaded.declaration.actions.is_empty()
                    {
                        let records = ctx
                            .records()
                            .await
                            .map_err(|error| error.to_string())?;
                        super::last_model(&records, &name)?
                    } else {
                        None
                    };
                    (
                        fresh
                            .or_else(|| saved.model.clone())
                            .unwrap_or_else(|| json!({})),
                        None,
                    )
                }
            }
        };
        let mailbox = self
            .build_mailbox(active, model, replay, shared, ctx)
            .await?;
        if let Some(mut slot) = registry {
            *slot = Arc::downgrade(&mailbox);
        }
        *session = Session::Live {
            digest: active.loaded.digest.clone(),
            mailbox: mailbox.clone(),
        };
        Ok(mailbox)
    }

    pub(super) async fn warm_mailboxes(
        &self,
        actives: &[Active],
        shared: &RunState,
        ctx: &PluginCtx,
    ) {
        let warm = actives.iter().filter(|active| {
            let plugin = &active.loaded.declaration;
            (plugin.hooks.view || plugin.hooks.start)
                && !is_off(&shared.failures, &plugin.name)
                && shared.slot(&plugin.name).try_lock().is_ok_and(|state| {
                    matches!(&*state, Session::Pending(saved) if saved.journal.is_none())
                })
        });
        futures_util::future::join_all(
            warm.map(|active| self.mailbox(active, shared, ctx)),
        )
        .await;
    }

    fn attach_view_drawer(
        &self,
        mut mailbox: Mailbox,
        active: &Active,
        live_turn: Arc<std::sync::atomic::AtomicU32>,
        ctx: &PluginCtx,
    ) -> Mailbox {
        if active.loaded.declaration.hooks.view {
            let id = ctx.run.clone();
            let chat = self.chat.clone();
            let decide = self.bindings.decide.is_some();
            let active_ref = self.active.clone();
            let plugin_name = active.loaded.declaration.name.clone();
            let fallback_settings = active.settings.clone();
            let registry = self
                .bindings
                .dispatch
                .as_ref()
                .map(|dispatch| dispatch.registry.clone());
            mailbox = mailbox.drawing(Hook::View.path(), move || {
                let turn = live_turn.load(std::sync::atomic::Ordering::Relaxed);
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
                Context {
                    site: chat.site(&id, turn, None),
                    decide,
                    now: now(),
                    settings,
                    ..Default::default()
                }
                .env(models)
            });
        }
        mailbox
    }

    async fn build_mailbox(
        &self,
        active: &Active,
        model: Value,
        replay: Option<Vec<crate::actor::Message>>,
        shared: &RunState,
        ctx: &PluginCtx,
    ) -> Result<Arc<Mailbox>, String> {
        let name = active.loaded.declaration.name.clone();
        let actor = active.loaded.actor(model.clone()).await?;
        let restoring = replay.is_some();
        let keep = Arc::new(RunKeep {
            ctx: ctx.clone(),
            plugin: name.clone(),
            failures: shared.failures.clone(),
            last_views: shared.last_views.clone(),
            digest: active.loaded.digest.clone(),
            journal: std::sync::Mutex::new(JournalKept {
                quiet: (!restoring).then_some(model),
                pending: Vec::new(),
            }),
        });
        let mailbox = match replay {
            Some(messages) => tokio::task::spawn_blocking(move || {
                Mailbox::replayed(actor, &messages, keep, RESUME_LIMIT)
            })
            .await
            .map_err(|error| format!("the plugin's VM stopped: {error}"))??,
            None => Mailbox::new(actor, keep),
        };
        let live_turn = shared.live_turn.clone();
        let mailbox =
            Arc::new(self.attach_view_drawer(mailbox, active, live_turn, ctx));
        // The hooks the journal had under way go on, each awaiting what
        // it awaited: what answers them now, they take.
        if restoring {
            let context =
                self.context(&ctx.run, shared.turn(), active, None).await;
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
                    if let Err(error) = mailbox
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
    pub(super) async fn draw_initial_views(
        &self,
        actives: &[Active],
        shared: &RunState,
        ctx: &PluginCtx,
        drawn: &mut HashMap<String, String>,
    ) -> Vec<Value> {
        let draws = actives.iter().map(|active| {
            drawn.insert(
                active.loaded.declaration.name.clone(),
                active.loaded.digest.clone(),
            );
            self.hooks(active, shared, ctx).view()
        });
        futures_util::future::join_all(draws)
            .await
            .into_iter()
            .flatten()
            .collect()
    }
}

#[derive(Clone, Copy)]
pub(super) struct Hooks<'a> {
    host: &'a Inner,
    active: &'a Active,
    shared: &'a RunState,
    ctx: &'a PluginCtx,
}

impl Hooks<'_> {
    pub(super) async fn call(
        self,
        hook: Hook,
        input: Value,
        reach: Arc<dyn Reach>,
    ) -> Option<Value> {
        self.invoke(&hook, input, reach, None).await?.ok()
    }

    pub(super) async fn view(self) -> Option<Value> {
        let view = self
            .call(Hook::View, Value::Null, Arc::new(NoReach))
            .await?;
        let plugin = self.active.loaded.declaration.name.clone();
        should_publish_view(&self.shared.last_views, &plugin, &view)
            .then(|| record_body(&Record::View { plugin, view }, None))
    }

    pub(super) async fn invoke(
        self,
        hook: &Hook,
        input: Value,
        reach: Arc<dyn Reach>,
        call: Option<&str>,
    ) -> Option<HookResult> {
        let Self {
            host,
            active,
            shared,
            ctx,
        } = self;
        let package = &active.loaded;
        let name = &package.declaration.name;
        if !hook.declared_in(&package.declaration)
            || is_off(&shared.failures, name)
        {
            return None;
        }
        let context = host.context(&ctx.run, shared.turn(), active, call).await;
        let started = std::time::Instant::now();
        let result = async {
            let mailbox = host
                .mailbox(active, shared, ctx)
                .await
                .map_err(HookError::Host)?;
            let models = host
                .bindings
                .dispatch
                .as_ref()
                .map_or_else(crate::runtime::plan_models, |dispatch| {
                    dispatch.registry.models_env()
                });
            let env = context.env(models);
            let limit = hook.limit_for(&package.declaration);
            let path = hook.path();
            if hook.draws() {
                let input = (!matches!(hook, Hook::View)).then_some(&input);
                return mailbox
                    .draw(&path, input, &env, limit)
                    .await
                    .map_err(HookError::Host);
            }
            let place = matches!(hook, Hook::Start)
                .then_some(heiko_ui_plugin::PLACE_MESSAGE);
            let cancel = match hook {
                Hook::RunEnd | Hook::Action(_) => {
                    tokio_util::sync::CancellationToken::new()
                }
                _ => ctx.cancel.child_token(),
            };
            let executor =
                crate::runtime::Executor::new(package, &context, reach);
            mailbox
                .call(path, input, env, &executor, limit, &cancel, place)
                .await
        }
        .await;
        let label = hook_name(hook);
        heiko_perf::record(
            "hook",
            &format!("{name} {label}"),
            started.elapsed(),
        );
        if let Err(error) = &result
            && !matches!((hook, error), (Hook::Tool(_), HookError::Raised(_)))
        {
            failed(
                &shared.failures,
                ctx,
                name.clone(),
                label,
                error.to_string(),
            )
            .await;
        }
        Some(result)
    }
}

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
    quiet: Option<Value>,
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
        self.pending.clear();
        self.quiet.replace(model).is_none()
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
                if journal.quiet.is_none() || durable {
                    let opens = journal.quiet.take();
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
