//! Pure-Tokio [`Host`] event loop (`WorkspaceEvent` in, [`HostOut`] out) with
//! zero UI-toolkit dependency (ADR 0028).
//!
//! Both the desktop Rune frontend and headless
//! `heiko serve` drive the exact same [`Host::drive`] engine.

use std::sync::{Arc, Mutex};

use heiko_agent::{
    agent::Prompt,
    event::{RunEvent, StopReason},
    tool::RunId,
};
use heiko_ui_plugin::app::Commit;
use heiko_ui_state::workspace::{RepoAction, RepoOperation};
use tokio::sync::{mpsc, oneshot};

use super::*;

mod events;
use events::handle_workspace_event;

/// What a running [`Host`] emits to its attached frontend (desktop Rune
/// [`Workspace`] or headless `heiko serve` mirror).
pub enum HostOut {
    Update(HostUpdate),
    Streamed(RunEvent),
    /// A plugin asked to open a URL in the system browser (e.g., OAuth).
    OpenUrl(String),
}

/// Cloneable sender for feeding [`WorkspaceEvent`]s into a running
/// [`Host::drive`] loop while keeping [`Host::busy`] accurate until the event
/// has been dispatched.
#[derive(Clone)]
pub struct HostEventsTx {
    tx: mpsc::UnboundedSender<(WorkspaceEvent, Option<Job>, Option<Commit>)>,
    host: std::sync::Weak<Host>,
}

impl HostEventsTx {
    /// Enqueues `event` for the host event loop.
    pub fn send(&self, event: WorkspaceEvent) {
        self.send_with_commit(event, None);
    }

    /// Enqueues `event` for the host event loop together with a phone
    /// [`Commit`] handle that is confirmed only once the change is durable.
    pub(crate) fn send_with_commit(
        &self,
        event: WorkspaceEvent,
        commit: Option<Commit>,
    ) {
        let guard = self.host.upgrade().map(|h| h.job());
        let _ = self.tx.send((event, guard, commit));
    }

    #[cfg(test)]
    pub(crate) fn disconnected() -> Self {
        let (tx, _rx) = mpsc::unbounded_channel();
        Self {
            tx,
            host: std::sync::Weak::new(),
        }
    }
}

/// Channels connecting a frontend to a running [`Host::drive`] loop.
pub struct HostChannels {
    /// Commands from the UI or connected phones into the host.
    pub events_tx: HostEventsTx,
    /// State updates, streamed run events, and side-effects from the host.
    /// Each item carries an optional [`Job`] guard keeping [`Host::busy`]
    /// accurate until the frontend applies it.
    pub updates_rx: mpsc::UnboundedReceiver<(HostOut, Option<Job>)>,
    /// Phone mirror channel (`heiko-phones`).
    pub mirrored: crate::mirror::Mirrored,
    /// Cancel to stop all host background loops cleanly.
    pub closed: tokio_util::sync::CancellationToken,
}

#[derive(Clone)]
pub(super) struct OutTx {
    tx: mpsc::UnboundedSender<(HostOut, Option<Job>)>,
    host: std::sync::Weak<Host>,
}

impl OutTx {
    pub(super) fn send(&self, out: HostOut) -> Result<(), ()> {
        let guard = self.host.upgrade().map(|h| h.job());
        self.tx.send((out, guard)).map_err(|_| ())
    }
}

pub(super) fn send_update(out: &OutTx, update: HostUpdate) {
    let _ = out.send(HostOut::Update(update));
}

pub(super) fn send_alert(out: &OutTx, title: impl Into<String>, error: String) {
    send_update(out, HostUpdate::alert(title, error));
}

/// Receives the next item from `rx`, returning `None` as soon as `closed`
/// fires or the channel closes.
pub(super) async fn recv_until_closed<T>(
    rx: &mut mpsc::UnboundedReceiver<T>,
    closed: &tokio_util::sync::CancellationToken,
) -> Option<T> {
    use futures_util::FutureExt as _;
    futures_util::select_biased! {
        _ = closed.cancelled().fuse() => None,
        item = rx.recv().fuse() => item,
    }
}

/// Runs `job` on `host`'s Tokio runtime, then runs `done` or `failed` on the
/// runtime as well, emitting [`HostOut`]s over `out` without touching any UI toolkit.
fn spawn_host_job<T, F>(
    host: &Arc<Host>,
    out: &OutTx,
    job: impl FnOnce(Arc<Host>) -> F + Send + 'static,
    done: impl FnOnce(T, &OutTx) + Send + 'static,
    failed: impl FnOnce(String, &OutTx) + Send + 'static,
) where
    T: Send + 'static,
    F: Future<Output = anyhow::Result<T>> + Send + 'static,
{
    let counted = host.job();
    let job = host.spawn(job);
    let out = out.clone();
    host.runtime.spawn(async move {
        let result = match job.await {
            Ok(result) => result.map_err(|error| format!("{error:#}")),
            Err(error) => Err(error.to_string()),
        };
        match result {
            Ok(value) => done(value, &out),
            Err(error) => failed(error, &out),
        }
        drop(counted);
    });
}

fn alert_handler(
    title: impl Into<String>,
) -> impl FnOnce(String, &OutTx) + Send + 'static {
    let title = title.into();
    move |error, out| send_alert(out, title, error)
}

/// Forwards each catalog the host pushes, refreshing forge repos whenever
/// forge sign-in changes.
fn show_catalogs(
    host: &Arc<Host>,
    out: &OutTx,
    closed: tokio_util::sync::CancellationToken,
) {
    let mut catalogs = host.follow_catalog();
    let host_weak = Arc::downgrade(host);
    let out = out.clone();
    host.runtime.spawn(async move {
        let mut signed_in = None;
        loop {
            let changed = tokio::select! {
                biased;
                () = closed.cancelled() => return,
                res = catalogs.changed() => res,
            };
            if changed.is_err() {
                return;
            }
            let Some(catalog) = catalogs.borrow_and_update().clone() else {
                continue;
            };
            let signing = catalog.pull_requests;
            if out
                .send(HostOut::Update(HostUpdate::catalog(catalog)))
                .is_err()
            {
                return;
            }
            if signed_in != Some(signing) {
                signed_in = Some(signing);
                match host_weak.upgrade() {
                    Some(host) if signing => list_forge_repos(&host, &out),
                    _ => send_update(
                        &out,
                        HostUpdate::Setup(SetupUpdate::Repos(Vec::new())),
                    ),
                }
            }
        }
    });
}

/// Lists the forge's repositories for setup to pick from, on the host's
/// runtime.
fn list_forge_repos(host: &Arc<Host>, out: &OutTx) {
    send_update(out, HostUpdate::Setup(SetupUpdate::ReposLoading));
    let listed = host.spawn(async move |host| host.forge_repos().await);
    let out = out.clone();
    host.runtime.spawn(async move {
        let update = match listed.await {
            Ok(Ok(repos)) => SetupUpdate::Repos(repos),
            Ok(Err(error)) => {
                eprintln!("heiko-ui: cannot list the forge's repos: {error:#}");
                SetupUpdate::ReposFailed(format!("{error:#}"))
            }
            Err(error) => {
                eprintln!("heiko-ui: cannot list the forge's repos: {error}");
                SetupUpdate::ReposFailed(error.to_string())
            }
        };
        send_update(&out, HostUpdate::Setup(update));
    });
}

/// A submission and its one completion path travel together in the FIFO.
pub(super) struct Say {
    prompt: Prompt,
    model: ModelChoice,
    reply: Reply,
}

enum Reply {
    Interface(Option<heiko_ui_state::RequestId>),
    Plugin(oneshot::Sender<anyhow::Result<()>>),
}

impl Say {
    pub(super) fn client(prompt: Prompt, model: ModelChoice) -> Self {
        Self {
            reply: Reply::Interface(prompt.request),
            prompt,
            model,
        }
    }
}

impl Reply {
    fn queued(self, run: RunId, text: String, out: &OutTx) {
        match self {
            Self::Interface(Some(request)) => {
                send_update(out, HostUpdate::Steered { run, text, request })
            }
            Self::Interface(None) => {}
            Self::Plugin(tx) => {
                let _ = tx.send(Ok(()));
            }
        }
    }

    fn finish(self, run: &RunId, out: &OutTx, result: anyhow::Result<()>) {
        match self {
            Self::Plugin(tx) => {
                let _ = tx.send(result);
            }
            Self::Interface(Some(request)) => send_update(
                out,
                HostUpdate::SayFinished {
                    run: run.clone(),
                    request,
                    error: result.err().map(|e| format!("{e:#}")),
                },
            ),
            Self::Interface(None) => {
                if let Err(error) = result {
                    send_alert(
                        out,
                        "Could not send the message",
                        format!("{error:#}"),
                    );
                }
            }
        }
    }
}

fn reject_follow_ups(host: &Host, run: &RunId, out: &OutTx, error: &str) {
    let waiting = host.run_table().entry(run).follow_up.clear();
    for say in waiting {
        say.reply
            .finish(run, out, Err(anyhow::anyhow!(error.to_owned())));
    }
}

fn submit(host: &Arc<Host>, run: RunId, say: Say, out: &OutTx) {
    let next = {
        let mut table = host.run_table();
        let entry = table.entry(&run);
        if entry
            .publication
            .as_ref()
            .is_some_and(|p| p.ending().is_some())
        {
            say.reply.finish(
                &run,
                out,
                Err(anyhow::anyhow!("This change is closed. Start a new run.")),
            );
            return;
        }
        // The steering channel and the receipt channel are unbounded.
        // Admit the message and send its receipt before the active turn
        // can return its unread inputs or accept a later message.
        if entry.follow_up.is_direct()
            && let Some(control) = entry.turn.admit(&say.prompt)
        {
            let text = say.prompt.text.clone();
            control.steer(say.prompt);
            say.reply.queued(run, text, out);
            return;
        }
        entry.follow_up.begin_or_queue(say)
    };
    if let Some(say) = next {
        deliver(host, run, say, out);
    }
}

fn deliver(host: &Arc<Host>, run: RunId, say: Say, out: &OutTx) {
    let Say {
        prompt,
        model,
        reply,
    } = say;
    let job_run = run.clone();
    let job = host.job();
    let delivery = host
        .spawn(async move |host| host.resume(&job_run, prompt, &model).await);
    let receiver = host.clone();
    let out = out.clone();
    host.runtime.spawn(async move {
        let result = delivery.await.unwrap_or_else(|error| Err(error.into()));
        if let Err(error) = &result {
            reject_follow_ups(&receiver, &run, &out, &format!("{error:#}"));
        }
        reply.finish(&run, &out, result);
        drop(job);
    });
}

/// Has what fills the `heiko.title` slot write `run`'s title from
/// `prompt`, keeps it in the store and shows it.
pub(super) fn title_in_background(
    host: &Arc<Host>,
    run: &RunId,
    prompt: &str,
    out: &OutTx,
) {
    let titler = host
        .slots
        .lock()
        .expect("not poisoned")
        .get(&heiko_ui_plugin::title::TITLE);
    let Some(titler) = titler else {
        return;
    };
    let model = host.choice_of(run).model;
    let job = {
        let (run, task) = (run.clone(), crate::titles::task(prompt));
        host.spawn(async move |writer| {
            let Some(title) = titler.write(&task, &model).await? else {
                return anyhow::Ok(None);
            };
            writer.store.set_title(&run.0, &title).await?;
            anyhow::Ok(Some(title))
        })
    };
    let run = run.clone();
    let out = out.clone();
    host.runtime.spawn(async move {
        let title = match job.await {
            Ok(Ok(Some(title))) => title,
            Ok(Ok(None)) => return,
            Ok(Err(error)) => {
                return eprintln!(
                    "heiko-ui: cannot title run {}: {error:#}",
                    run.0
                );
            }
            Err(error) => {
                return eprintln!(
                    "heiko-ui: cannot title run {}: {error}",
                    run.0
                );
            }
        };
        send_update(&out, HostUpdate::Titled { run, title });
    });
}

/// A background result belongs to its tool card, independently of whether
/// it also needs to reach the model.
fn wake(
    host: &Arc<Host>,
    run: RunId,
    result: heiko_ui_plugin::Wake,
    out: &OutTx,
) {
    let Some(first) = host
        .run_table()
        .entry(&run)
        .completions
        .begin_or_queue(result)
    else {
        return;
    };
    let out = out.clone();
    let job = host.job();
    host.spawn(async move |host| {
        let _job = job;
        let mut next = Some(first);
        while let Some(heiko_ui_plugin::Wake { ended, text }) = next {
            match host.record_call_end(&run, &ended).await {
                Ok(()) => {
                    send_update(
                        &out,
                        HostUpdate::CallEnded {
                            run: run.clone(),
                            ended,
                        },
                    );
                    if let Some(text) = text {
                        let message = Say::client(
                            Prompt::background(text),
                            host.choice_of(&run),
                        );
                        submit(&host, run.clone(), message, &out);
                    }
                }
                Err(error) => send_alert(
                    &out,
                    "Could not record the tool result",
                    format!("{error:#}"),
                ),
            }
            next = host.run_table().entry(&run).completions.take_next();
        }
    });
}

/// A host read or delivery returns one reply to its original caller.
fn reply<
    T: Send + 'static,
    F: Future<Output = anyhow::Result<T>> + Send + 'static,
>(
    host: &Arc<Host>,
    out: &OutTx,
    done: oneshot::Sender<anyhow::Result<T>>,
    job: impl FnOnce(Arc<Host>) -> F + Send + 'static,
) {
    let done = Answer::new(done);
    let failed = done.clone();
    spawn_host_job(
        host,
        out,
        job,
        move |value, _| done.send(Ok(value)),
        move |error, _| failed.send(Err(anyhow::anyhow!(error))),
    );
}

/// Answers what a plugin's host half asked of the conversations (ADR 0037).
fn answer(host: &Arc<Host>, ask: conversations::Ask, out: &OutTx) {
    match ask {
        conversations::Ask::Chat { agent, run, done } => {
            let done = Answer::new(done);
            let failed = done.clone();
            spawn_host_job(
                host,
                out,
                async move |host| {
                    host.conversation_for(agent, run.as_deref()).await
                },
                move |(chat, view), out| {
                    // A new chat: every interface lists it.
                    if let Some(view) = view {
                        send_update(out, HostUpdate::Run(Box::new(view)));
                    }
                    done.send(Ok(chat));
                },
                move |error, _| failed.send(Err(anyhow::anyhow!(error))),
            );
        }
        conversations::Ask::Turn { turn, done } => {
            reply(host, out, done, async move |host| host.receive(turn).await);
        }
        conversations::Ask::Wake { run, text, done } => {
            wake_chat(host, run, text, done, out);
        }
        conversations::Ask::Repositories { agent, inbox, done } => {
            reply(host, out, done, async move |host| {
                host.agent_repositories(agent, &inbox).await
            });
        }
        conversations::Ask::RequestRepository {
            actor,
            inbox,
            repo,
            done,
        } => {
            reply(host, out, done, async move |host| {
                host.request_repository(actor, &inbox, repo).await
            });
        }
        conversations::Ask::ReviewRepository { review, done } => {
            reply(host, out, done, async move |host| {
                host.review_repository(review).await
            });
        }
        conversations::Ask::GithubAccess { agent, done } => {
            let _ = done.send(host.github_access(agent));
        }
        conversations::Ask::AgentPull { caller, request } => {
            let job = host.job();
            host.spawn(async move |host| {
                let _job = job;
                let result = host.agent_pull(&caller, request).await;
                let _ = caller.done.send(result);
            });
        }
        conversations::Ask::Github { caller, read, done } => {
            reply(host, out, done, async move |host| {
                host.github_read(caller, read).await
            });
        }
        conversations::Ask::Start { opening, done } => {
            start_for_plugin(host, opening, Answer::new(done), out);
        }
        conversations::Ask::Steer {
            owner,
            run,
            prompt,
            done,
        } => {
            let model = match host.conversation_choice(owner, Some(&run)) {
                Ok(model) => model,
                Err(error) => {
                    let _ = done.send(Err(error));
                    return;
                }
            };
            submit(
                host,
                run,
                Say {
                    prompt,
                    model,
                    reply: Reply::Plugin(done),
                },
                out,
            );
        }
    }
}

/// Report a new session once. A replay only needs the original receipt.
fn start_for_plugin(
    host: &Arc<Host>,
    opening: conversations::Opening,
    done: Answer<RunId>,
    out: &OutTx,
) {
    use conversations::Opened;
    let (titler, failed) = (host.clone(), done.clone());
    spawn_host_job(
        host,
        out,
        async move |host| opening.start(&host).await,
        move |opened, out| match opened {
            Opened::Existing(id) => done.send(Ok(id)),
            Opened::Started(view, title) => {
                let run = view.id.clone();
                send_update(out, HostUpdate::Run(view));
                flush_unshown(&titler, &run, out);
                done.send(Ok(run.clone()));
                title_in_background(&titler, &run, &title, out);
            }
        },
        move |error, _| failed.send(Err(anyhow::anyhow!(error))),
    );
}

/// Starts a turn of `run` on heiko's `text`, on the model it last ran on.
fn wake_chat(
    host: &Arc<Host>,
    run: RunId,
    text: String,
    done: oneshot::Sender<anyhow::Result<heiko_ui_plugin::Waking>>,
    out: &OutTx,
) {
    use heiko_ui_plugin::Waking;
    let answer = Answer::new(done);
    let failed = answer.clone();
    spawn_host_job(
        host,
        out,
        async move |host| {
            if host.is_running(&run) {
                return Ok(Waking::Busy);
            }
            if !host.wakeable(&run).await? {
                return Ok(Waking::Gone);
            }
            let choice = host.choice_of(&run);
            host.resume_by_heiko(&run, &text, &choice).await?;
            Ok(Waking::Started)
        },
        move |waking, _| answer.send(Ok(waking)),
        move |error, _| failed.send(Err(anyhow::anyhow!(error))),
    );
}

/// Persists `crdt.cbor` in a tracked host job, optionally followed by saving
/// interface state (`ui.json`). Confirms
/// `commit` only if every requested save succeeds.
fn save_crdt_bg(host: &Arc<Host>, save_ui: bool, commit: Option<Commit>) {
    let counted = host.job();
    host.spawn(async move |host| {
        let _counted = counted;
        let mut ok = true;
        if let Err(error) = host.save_crdt().await {
            eprintln!("heiko-ui: cannot save CRDT state: {error:#}");
            ok = false;
        }
        if save_ui && let Err(error) = host.save_ui().await {
            eprintln!("heiko-ui: cannot save the interface's state: {error:#}");
            ok = false;
        }
        if let Some(commit) = commit {
            if ok {
                commit.confirm();
            } else {
                commit.reject();
            }
        }
    });
}

/// Thread-safe one-shot answer cell shared between `done` and `failed` hooks.
struct Answer<T = ()>(Arc<Mutex<Option<oneshot::Sender<anyhow::Result<T>>>>>);

impl<T> Clone for Answer<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> Answer<T> {
    fn new(done: oneshot::Sender<anyhow::Result<T>>) -> Self {
        Self(Arc::new(Mutex::new(Some(done))))
    }

    fn send(&self, result: anyhow::Result<T>) {
        if let Some(done) = self.0.lock().expect("not poisoned").take() {
            let _ = done.send(result);
        }
    }
}

/// The reservation owns the catalog entry until the operation finishes.
/// Dropping a cancelled job also releases its slot for other windows.
struct Maintenance {
    host: Arc<Host>,
    repo: super::config::Listed,
    scope: RepoOperation,
}

impl Maintenance {
    fn claim(
        host: &Arc<Host>,
        scope: &RepoOperation,
    ) -> Result<Self, &'static str> {
        let repo = {
            let mut catalog = host.catalog_state();
            let repo = catalog
                .list
                .manageable(&scope.repository)
                .filter(|repo| repo.registration() == Some(scope.registration))
                .ok_or("The repository is no longer available.")?
                .clone();
            match catalog.maintenance.entry(repo.id.clone()) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(scope.action);
                }
                std::collections::btree_map::Entry::Occupied(_) => {
                    return Err("The repository is busy.");
                }
            }
            repo
        };
        let claim = Self {
            host: host.clone(),
            repo,
            scope: scope.clone(),
        };
        host.catalog_changed();
        Ok(claim)
    }

    async fn perform(self) -> anyhow::Result<()> {
        match self.scope.action {
            RepoAction::Update => {
                self.host.update_listed(&self.repo).await.map(drop)
            }
            RepoAction::Remove => {
                self.host
                    .remove_listed(
                        self.repo.id.clone(),
                        self.scope.registration,
                    )
                    .await
            }
        }
    }
}

impl Drop for Maintenance {
    fn drop(&mut self) {
        self.host.catalog_state().maintenance.remove(&self.repo.id);
        self.host.catalog_changed();
    }
}

fn repository_in_background(
    host: &Arc<Host>,
    out: &OutTx,
    scope: RepoOperation,
    commit: Option<Commit>,
) {
    let action = scope.action;
    let claim = Maintenance::claim(host, &scope);
    let out = out.clone();
    let finish = move |error: Option<&'static str>| {
        send_update(
            &out,
            HostUpdate::RepositoryFinished {
                scope,
                error: error.map(str::to_owned),
            },
        );
        if let Some(commit) = commit {
            commit.confirm();
        }
    };
    let job = match claim {
        Ok(claim) => host.runtime.spawn(claim.perform()),
        Err(error) => return finish(Some(error)),
    };
    let counted = host.job();
    host.runtime.spawn(async move {
        let _counted = counted;
        let error = match job.await {
            Ok(Ok(())) => None,
            failure => {
                eprintln!("heiko-ui: {action:?} failed: {failure:?}");
                Some(match action {
                    RepoAction::Update => "Could not update this repository.",
                    RepoAction::Remove => "Could not remove this repository.",
                })
            }
        };
        finish(error);
    });
}

/// Sends every event and plugin record buffered while `run`'s initial
/// [`RunView`] was still being constructed, in arrival order.
fn flush_unshown(host: &Host, run: &RunId, out: &OutTx) {
    for item in host.take_unshown(run) {
        match item {
            Unshown::Event(event) => {
                let _ = out.send(HostOut::Streamed(event));
            }
            Unshown::PluginRecord { run, plugin, body } => {
                send_update(
                    out,
                    HostUpdate::PluginRecord { run, plugin, body },
                );
            }
        }
    }
}

/// Concurrent copies share a write. Once it finishes, the store owns
/// the receipt and the host can forget every waiting connection.
#[derive(Default)]
pub(super) struct Launching(
    Mutex<std::collections::HashMap<heiko_ui_state::RequestId, Waiting>>,
);

struct Waiting {
    origin: SessionOrigin,
    commits: Vec<Commit>,
}

impl Launching {
    fn begin(
        &self,
        request: heiko_ui_state::RequestId,
        origin: &SessionOrigin,
        commit: Option<Commit>,
    ) -> bool {
        use std::collections::hash_map::Entry;
        let mut pending = self.0.lock().expect("not poisoned");
        match pending.entry(request) {
            Entry::Vacant(slot) => {
                slot.insert(Waiting {
                    origin: origin.clone(),
                    commits: commit.into_iter().collect(),
                });
                true
            }
            Entry::Occupied(mut slot) => {
                if &slot.get().origin == origin {
                    slot.get_mut().commits.extend(commit);
                }
                false
            }
        }
    }

    fn finish(&self, request: heiko_ui_state::RequestId) -> Vec<Commit> {
        self.0
            .lock()
            .expect("not poisoned")
            .remove(&request)
            .expect("one result per launch")
            .commits
    }
}

impl Host {
    /// Starts the pure-Tokio host event loop without any UI-toolkit dependency.
    ///
    /// Consumes both `self` and its one-shot [`HostWiring`], returning the
    /// shared [`Arc<Host>`] and [`HostChannels`] (`events_tx` in, `updates_rx`
    /// out, `mirrored`, and `closed` cancellation token).
    pub fn drive(self, wiring: HostWiring) -> (Arc<Host>, HostChannels) {
        let HostWiring {
            mut events,
            mut pushed,
            mut asked,
            mirrored,
        } = wiring;
        let host = Arc::new(self);
        let closed = host.detach_token.clone();

        let (raw_events_tx, mut ws_events_rx) = mpsc::unbounded_channel();
        let events_tx = HostEventsTx {
            tx: raw_events_tx,
            host: Arc::downgrade(&host),
        };
        let (raw_out_tx, updates_rx) = mpsc::unbounded_channel();
        let out_tx = OutTx {
            tx: raw_out_tx,
            host: Arc::downgrade(&host),
        };

        show_catalogs(&host, &out_tx, closed.clone());
        // Non-blocking startup model sync across all signed-in providers:
        // replaces cached catalogs on success and silently keeps the disk
        // cache / compiled baseline when offline.
        {
            let host_sync = host.clone();
            let closed_sync = closed.clone();
            host.runtime.spawn(async move {
                tokio::select! {
                    biased;
                    () = closed_sync.cancelled() => {}
                    _ = host_sync.sync_models() => {}
                }
            });
        }

        // Coalesced keep-pushing worker triggered by both `TurnEnd` and
        // `on_commit` (including post-`RunEnd` `commit_pending` — issue #33).
        {
            let host_weak = Arc::downgrade(&host);
            let out = out_tx.clone();
            let closed = closed.clone();
            let wanted = host.keep_push_wanted.clone();
            host.runtime.spawn(async move {
                loop {
                    tokio::select! {
                        biased;
                        () = closed.cancelled() => return,
                        () = wanted.notified() => {}
                    }
                    let Some(host) = host_weak.upgrade() else {
                        return;
                    };
                    let targets = std::mem::take(
                        &mut *host
                            .keep_push_dirty
                            .lock()
                            .expect("not poisoned"),
                    );
                    for run in targets {
                        // The run committed: say where it is now, so its
                        // validation is read against it (ADR 0082).
                        if let Ok(revision) = host.revision(&run).await {
                            send_update(
                                &out,
                                HostUpdate::Revision {
                                    run: run.clone(),
                                    revision,
                                },
                            );
                        }
                        if !host.keeps_pushing(&run) {
                            continue;
                        }
                        match host.push_later_commits(&run).await {
                            Ok(true) => {
                                ensure_pr_watcher(&host, run);
                            }
                            Ok(false) => {}
                            Err(error) => {
                                eprintln!(
                                    "heiko-ui: cannot push the turn: {error:#}"
                                );
                            }
                        }
                    }
                }
            });
        }

        // Load history first. A live review may advance while a checkout
        // is being opened, so replay the session ID through the same queue.
        {
            let history = host.spawn(async move |host| {
                let runs = host.history().await?;
                let shipped = host.restore_reviews().await?;
                anyhow::Ok((runs, shipped))
            });
            let out = out_tx.clone();
            let host_watch = host.clone();
            host.runtime.spawn(async move {
                match history.await {
                    Ok(Ok((runs, shipped))) => {
                        send_update(&out, HostUpdate::History(runs));
                        for (run, review) in shipped {
                            let should_watch = review.pull().is_some()
                                && review.ending().is_none();
                            if review.ending().is_none()
                                && let Ok(revision) =
                                    host_watch.revision(&run).await
                            {
                                send_update(
                                    &out,
                                    HostUpdate::Revision {
                                        run: run.clone(),
                                        revision,
                                    },
                                );
                            }
                            host_watch.review_changed(&run);
                            if should_watch {
                                ensure_pr_watcher(&host_watch, run);
                            }
                        }
                    }
                    Ok(Err(error)) => {
                        eprintln!("heiko-ui: cannot read past runs: {error:#}")
                    }
                    Err(error) => {
                        eprintln!("heiko-ui: cannot read past runs: {error}")
                    }
                }
            });
        }

        // Incoming WorkspaceEvents (from desktop Rune or headless mirror).
        {
            let (host_weak, out, closed) =
                (Arc::downgrade(&host), out_tx.clone(), closed.clone());
            host.runtime.spawn(async move {
                while let Some((event, _guard, commit)) =
                    recv_until_closed(&mut ws_events_rx, &closed).await
                {
                    let Some(host) = host_weak.upgrade() else {
                        return;
                    };
                    handle_workspace_event(&host, event, &out, commit);
                }
            });
        }

        // Plugin conversation asks (ADR 0037).
        {
            let (host_weak, out, closed) =
                (Arc::downgrade(&host), out_tx.clone(), closed.clone());
            host.runtime.spawn(async move {
                while let Some(ask) =
                    recv_until_closed(&mut asked, &closed).await
                {
                    let Some(host) = host_weak.upgrade() else {
                        return;
                    };
                    answer(&host, ask, &out);
                }
            });
        }

        // Plugin host-half pushes.
        {
            let (host_weak, out, closed) =
                (Arc::downgrade(&host), out_tx.clone(), closed.clone());
            host.runtime.spawn(async move {
                while let Some(push) =
                    recv_until_closed(&mut pushed, &closed).await
                {
                    let Some(host) = host_weak.upgrade() else {
                        return;
                    };
                    hosted::apply_push(&host, push, &out);
                }
            });
        }

        // One queue orders each session's input, output and review changes.
        {
            let (host_ref, out, closed) =
                (host.clone(), out_tx, closed.clone());
            host.runtime.spawn(async move {
                while let Some(event) =
                    recv_until_closed(&mut events, &closed).await
                {
                    let event = match event {
                        SessionEvent::Run(event) => event,
                        SessionEvent::Pictures(run, pictures) => {
                            send_update(
                                &out,
                                HostUpdate::Pictures { run, pictures },
                            );
                            continue;
                        }
                        SessionEvent::ToolCompleted(run, result) => {
                            wake(&host_ref, run, result, &out);
                            continue;
                        }
                        SessionEvent::Review(run) => {
                            if let Some(review) = host_ref.review(&run) {
                                send_update(
                                    &out,
                                    HostUpdate::Review {
                                        run,
                                        review: Box::new(review),
                                    },
                                );
                            }
                            continue;
                        }
                        SessionEvent::Resumed(resume) => {
                            send_update(&out, HostUpdate::Resumed(resume));
                            continue;
                        }
                    };
                    if heiko_ui_state::workspace::is_streaming_delta(&event) {
                        if !host_ref.hold_unshown(&event)
                            && out.send(HostOut::Streamed(event)).is_err()
                        {
                            break;
                        }
                        continue;
                    }
                    if let RunEvent::RunEnd { .. } = &event {
                        host_ref.catalog_changed();
                    }
                    // vcs_new and vcs_undo can move the head without a commit
                    // hook. Refresh the review even when pushes are manual.
                    if let RunEvent::TurnEnd { run, .. } = &event
                        && host_ref.has_review(run)
                    {
                        host_ref.notify_keep_push(run);
                    }
                    let stopped = match &event {
                        RunEvent::RunEnd {
                            run,
                            stop: StopReason::Error(_),
                            ..
                        } => host_ref.stopped_for(run),
                        _ => None,
                    };
                    let next =
                        if let RunEvent::RunEnd { run, stop, .. } = &event {
                            host_ref.watch_idle(run);
                            if *stop == StopReason::Cancelled {
                                reject_follow_ups(
                                    &host_ref,
                                    run,
                                    &out,
                                    "The run was cancelled",
                                );
                                None
                            } else {
                                host_ref
                                    .run_table()
                                    .entry(run)
                                    .follow_up
                                    .take_next()
                                    .map(|say| (run.clone(), say))
                            }
                        } else {
                            None
                        };
                    let held = host_ref.hold_unshown(&event);
                    if !held && out.send(HostOut::Streamed(event)).is_err() {
                        break;
                    }
                    if let Some(stopped) = stopped {
                        send_update(&out, HostUpdate::Stopped(stopped));
                    }
                    if let Some((run, say)) = next {
                        deliver(&host_ref, run, say, &out);
                    }
                }
            });
        }

        let channels = HostChannels {
            events_tx,
            updates_rx,
            mirrored,
            closed,
        };
        (host, channels)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use heiko_ui_plugin::Push;
    use heiko_ui_state::HostCommand;
    use serde_json::json;

    use super::*;
    pub(super) use crate::test_support::test_host;
    use crate::test_support::{
        multi_thread_runtime,
        test_host_config,
        test_host_multi_thread,
        test_host_with_config,
    };

    type OutRx = mpsc::UnboundedReceiver<(HostOut, Option<Job>)>;

    fn out_channel(host: &Arc<Host>) -> (OutTx, OutRx) {
        let (tx, rx) = mpsc::unbounded_channel();
        (
            OutTx {
                tx,
                host: Arc::downgrade(host),
            },
            rx,
        )
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "test helper driving an in-memory host"
    )]
    fn block_on<F: Future>(host: &Host, future: F) -> F::Output {
        host.runtime.block_on(future)
    }

    fn recv_out(host: &Host, rx: &mut OutRx) -> HostOut {
        block_on(host, async {
            tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
                .await
                .expect("host update timed out")
                .expect("host output channel closed")
                .0
        })
    }

    #[test]
    fn manual_agent_launches_exclude_the_plugin_checkout() {
        use crate::host::config::RepoSource;
        let (_dir, host) = test_host();
        let add = |name: &str, source| {
            host.catalog_state()
                .list
                .register(Path::new(name), source)
                .unwrap()
                .id
        };
        let plugins = add("plugins", RepoSource::Plugins);
        let ordinary = add("ordinary", RepoSource::Existing);
        let agent =
            OwnerId::Agent(heiko_ui_plugin::agents::AgentId::allocate());
        assert!(host.acquire(agent, &plugins).is_err());
        assert!(host.acquire(OwnerId::Personal, &plugins).is_ok());
        assert!(host.acquire(agent, &ordinary).is_ok());
        let registration = host
            .acquire(agent, &ordinary)
            .unwrap()
            .registration()
            .unwrap();
        host.catalog_state()
            .list
            .hide(&ordinary, registration)
            .unwrap();
        assert!(host.acquire(agent, &ordinary).is_err());
    }

    fn interface_launch(request: heiko_ui_state::RequestId) -> WorkspaceEvent {
        WorkspaceEvent::Command(HostCommand::NewRun {
            request,
            owner: OwnerId::Personal,
            checkout: None,
            prompt: "start a chat".into(),
            images: Vec::new(),
            issue: None,
            model: ModelChoice::default(),
        })
    }

    #[test]
    fn a_phone_launch_cannot_claim_an_issue_receipt() {
        let (_dir, host) = test_host();
        let (out, mut rx) = out_channel(&host);
        let request =
            uuid::Builder::from_custom_bytes([1; 16]).into_uuid().into();
        let event = interface_launch(request);
        let (commit, mut ack) = commit_oneshot();
        handle_workspace_event(&host, event, &out, Some(commit));
        assert_eq!(ack.try_recv(), Ok(false));
        assert!(matches!(
            recv_out(&host, &mut rx),
            HostOut::Update(HostUpdate::LaunchFailed { request: id, .. }) if id == request
        ));
        assert!(
            block_on(&host, host.store.launched(request))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn copies_of_a_launch_share_acceptance_and_its_durable_run() {
        let (_dir, host) = test_host();
        let (out, mut rx) = out_channel(&host);
        let request = heiko_ui_state::RequestId::fresh();
        let event = interface_launch(request);
        let deliver = || {
            let (commit, rx) = commit_oneshot();
            handle_workspace_event(&host, event.clone(), &out, Some(commit));
            rx
        };
        // Nothing can run on the current-thread runtime before block_on.
        let mut first = deliver();
        let mut next = deliver();
        for ack in [&mut first, &mut next] {
            assert_eq!(
                ack.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            );
        }
        // Retry on a second connection at the first possible instant:
        // the first channel wakes its reader inside send().
        struct Retry {
            host: Arc<Host>,
            event: WorkspaceEvent,
            out: OutTx,
        }
        impl std::task::Wake for Retry {
            fn wake(self: Arc<Self>) {
                handle_workspace_event(
                    &self.host,
                    self.event.clone(),
                    &self.out,
                    None,
                );
            }
        }
        let (out, mut retried) = out_channel(&host);
        let waker = std::task::Waker::from(Arc::new(Retry {
            host: host.clone(),
            event: event.clone(),
            out,
        }));
        let mut cx = std::task::Context::from_waker(&waker);
        assert!(rx.poll_recv(&mut cx).is_pending());
        let HostOut::Update(HostUpdate::Launched { view: replay, .. }) =
            recv_out(&host, &mut retried)
        else {
            panic!("expected a reply to the retry")
        };
        let HostOut::Update(HostUpdate::Launched { view, .. }) =
            recv_out(&host, &mut rx)
        else {
            panic!("expected an accepted launch")
        };
        assert!(first.try_recv().unwrap());
        assert!(next.try_recv().unwrap());
        let record = block_on(&host, host.store.launched(request))
            .unwrap()
            .unwrap();
        assert_eq!(record.id, view.id.0.as_ref());
        assert!(host.launching.0.lock().unwrap().is_empty());
        assert_eq!(replay.id, view.id);
        assert_eq!(block_on(&host, host.history()).unwrap().len(), 1);
        host.cancel_all();
        host.detach();
    }

    fn commit_oneshot() -> (Commit, tokio::sync::oneshot::Receiver<bool>) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let commit = Commit::new(move |ok| {
            let _ = tx.send(ok);
        });
        (commit, rx)
    }

    fn commit_sync() -> (Commit, std::sync::mpsc::Receiver<bool>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let commit = Commit::new(move |ok| {
            let _ = tx.send(ok);
        });
        (commit, rx)
    }

    fn phone_ui_edit(ts: u64, value: &str) -> WorkspaceEvent {
        let phone_replica = heiko_crdt::dot::ReplicaId::random();
        let stamp = heiko_crdt::dot::Hlc::new(
            heiko_crdt::WallNanos::from_nanos(ts),
            0,
            phone_replica,
        );
        let mut delta = heiko_ui_state::class_a::ClassAState::new();
        delta.set_ui(
            "todo",
            "filter",
            Some(json!(value)),
            phone_replica,
            stamp,
        );
        WorkspaceEvent::Command(HostCommand::Ui {
            event: heiko_ui_plugin::UiEvent {
                plugin: "todo".into(),
                key: "filter".into(),
                value: Some(json!(value)),
            },
            class_a: Some(heiko_ui_state::workspace::ClassAEdit::new(
                stamp, delta,
            )),
        })
    }

    fn read_persisted_ui(path: &Path) -> Option<serde_json::Value> {
        let bytes = std::fs::read(path).ok()?;
        let persisted: crdt::Replica =
            heiko_crdt::canonical::decode(&bytes).ok()?;
        persisted.state.ui_value("todo", "filter")?.cloned()
    }

    #[test]
    fn client_repository_add_host_replies_for_one_clone_attempt() {
        let (_dir, host) = test_host();
        use heiko_ui_state::RequestId;

        use crate::setup::ImportOutcome;
        let request = RequestId::fresh();
        let event = WorkspaceEvent::Command(HostCommand::CloneRepo {
            name: "team/library".parse().unwrap(),
            request,
        });
        let (out, mut rx) = out_channel(&host);
        let (commit, delivered) = commit_oneshot();
        handle_workspace_event(&host, event.clone(), &out, Some(commit));
        handle_workspace_event(&host, event, &out, None);
        let (finished, delivered) = block_on(&host, async {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                (rx.recv().await.unwrap().0, delivered.await.unwrap())
            })
            .await
            .unwrap()
        });
        let HostOut::Update(HostUpdate::Setup(reply)) = finished else {
            panic!("expected an import reply");
        };
        assert_eq!(
            reply,
            SetupUpdate::CloneFinished {
                request,
                result: ImportOutcome::Failed
            }
        );
        assert!(delivered);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn delayed_repository_removal_cannot_retire_a_new_registration() {
        use heiko_ui_plugin::agents::{AgentId, work::RepositoryPermission};

        use crate::host::config::RepoSource;

        let (dir, host) = test_host();
        let path = dir.path().join("checkout");
        let register = || {
            host.catalog_state()
                .list
                .register(&path, RepoSource::Existing)
                .unwrap()
        };
        let first = register();
        let scope = RepoOperation {
            repository: first.id.clone(),
            registration: first.agent_access.unwrap().registration,
            action: RepoAction::Remove,
            request: uuid::Uuid::new_v4(),
        };
        // A phone can deliver its command after the desktop has re-added
        // the folder. Even a removal already claimed must check at commit.
        let bytes = minicbor::to_vec(HostCommand::Repository {
            scope: scope.clone(),
        })
        .unwrap();
        let pending = Maintenance::claim(&host, &scope).unwrap();
        block_on(&host, host.remove_repo(&first.name)).unwrap();
        let second = register();
        assert_eq!(second.id, first.id);
        let agent = AgentId::allocate();
        let access = second.agent_access.unwrap();
        assert_ne!(access.registration, scope.registration);
        let grant = access.change(
            &second.id,
            agent,
            RepositoryPermission::Checkout,
            true,
        );
        host.catalog_state().list.grant(&grant).unwrap();
        assert!(block_on(&host, pending.perform()).is_err());

        let (out, mut rx) = out_channel(&host);
        let command = minicbor::decode(&bytes).unwrap();
        handle_workspace_event(
            &host,
            WorkspaceEvent::Command(command),
            &out,
            None,
        );
        assert!(matches!(recv_out(&host, &mut rx),
            HostOut::Update(HostUpdate::RepositoryFinished { scope: rejected, error: Some(_) }) if rejected == scope));
        let catalog = host.catalog_state();
        let repo = catalog.list.manageable(&second.id).unwrap();
        assert!(repo.for_agent(agent).is_some());
        assert_eq!(repo.registration(), Some(access.registration));
    }

    #[test]
    fn repository_operations_claim_exact_ids_and_roll_back_failed_removals() {
        let (dir, host) = test_host();
        let repository = host
            .catalog_state()
            .list
            .named(
                "display-name".into(),
                dir.path().join("checkout"),
                crate::host::config::RepoSource::Existing,
            )
            .unwrap();
        let original = host.catalog_state().list.clone();
        let scope = RepoOperation {
            registration: original
                .manageable(&repository)
                .unwrap()
                .registration()
                .unwrap(),
            repository,
            action: RepoAction::Remove,
            request: uuid::Uuid::new_v4(),
        };
        let (out, mut rx) = out_channel(&host);
        let stale = RepoOperation {
            repository: RepoId("display-name".into()),
            ..scope.clone()
        };
        handle_workspace_event(
            &host,
            WorkspaceEvent::Command(HostCommand::Repository {
                scope: stale.clone(),
            }),
            &out,
            None,
        );
        assert!(
            matches!(rx.try_recv().unwrap().0, HostOut::Update(HostUpdate::RepositoryFinished {
            scope: finished, error: Some(_),
        }) if finished == stale)
        );
        let guard = Maintenance::claim(&host, &scope).unwrap();
        assert!(
            Maintenance::claim(
                &host,
                &RepoOperation {
                    action: RepoAction::Update,
                    ..scope.clone()
                }
            )
            .is_err()
        );
        drop(guard);
        assert!(host.catalog_state().maintenance.is_empty());
        std::fs::create_dir(dir.path().join("repositories.json")).unwrap();
        handle_workspace_event(
            &host,
            WorkspaceEvent::Command(HostCommand::Repository {
                scope: scope.clone(),
            }),
            &out,
            None,
        );
        let result = recv_out(&host, &mut rx);
        assert!(
            matches!(result, HostOut::Update(HostUpdate::RepositoryFinished {
            scope: finished, error: Some(_),
        }) if finished == scope)
        );
        assert!(host.catalog_state().maintenance.is_empty());
        assert_eq!(host.catalog_state().list, original);
    }

    #[test]
    fn client_models_page_host_rejects_missing_catalog_identity() {
        let (_dir, host) = test_host();
        let prior = host.models().settings;
        let (out, mut rx) = out_channel(&host);
        use heiko_ui_state::models::{
            Effort,
            InferenceOverride,
            InferenceTarget,
            ModelChoice,
        };

        for command in [
            HostCommand::SetDefaultModel {
                choice: ModelChoice::new("retired-model", Effort::default()),
                catalog_provider: Some("disconnected-provider".into()),
                class_a: None,
            },
            HostCommand::SetInference {
                target: InferenceTarget::App,
                choice: Some(InferenceOverride::Model(
                    "retired-model".to_owned().try_into().unwrap(),
                )),
            },
        ] {
            let (commit, resolution) = commit_oneshot();
            handle_workspace_event(
                &host,
                WorkspaceEvent::Command(command),
                &out,
                Some(commit),
            );
            assert!(block_on(&host, resolution).unwrap());
            assert!(matches!(
                rx.try_recv().unwrap().0,
                HostOut::Update(HostUpdate::Alert { title, .. })
                    if title == heiko_ui_state::models::SELECTION_UNAVAILABLE
            ));
            assert!(rx.try_recv().is_err());
            assert_eq!(host.models().settings, prior);
        }
    }

    #[test]
    fn a_live_burst_belongs_to_the_turn_that_received_it() {
        use heiko_agent::agent::Agent;
        use heiko_testing::scripted::ScriptedModel;
        use heiko_ui_state::RequestId;

        let (_dir, host) = test_host();
        let (out, mut rx) = out_channel(&host);
        block_on(&host, async {
            let agent = Agent::new(ScriptedModel::new().turn(|t| t.text("ok")));
            let turn = agent.start("first", &host.store);
            let run = turn.id();
            host.run_table().entry(&run).turn.start(7, turn.control());
            host.run_table().entry(&run).turn.stored(7);
            let expected = [RequestId::fresh(), RequestId::fresh()];
            for request in expected {
                let mut prompt = Prompt::new("same words");
                prompt.request = Some(request);
                submit(
                    &host,
                    run.clone(),
                    Say::client(prompt, ModelChoice::default()),
                    &out,
                );
            }
            // End the turn before letting any background job run. Neither
            // message may jump ahead of its peer or escape cancellation.
            let unread = host.run_table().entry(&run).turn.end(7);
            assert_eq!(
                unread.into_iter().map(|p| p.request).collect::<Vec<_>>(),
                expected.map(Some)
            );
            for request in expected {
                assert!(
                    matches!(rx.try_recv().unwrap().0, HostOut::Update(HostUpdate::Steered{
                    run:to,request:id,..
                }) if to==run && id==request)
                );
            }
            turn.cancel();
            let _ = turn.outcome().await;
        });
    }

    #[test]
    fn a_finishing_session_does_not_block_another_sessions_tool_result() {
        use heiko_agent::agent::Agent;
        use heiko_testing::scripted::ScriptedModel;
        use heiko_ui_plugin::{LaterEnd, Wake};
        use tokio::time::{Duration, timeout};

        let (_dir, host) = test_host();
        let (out, mut rx) = out_channel(&host);
        block_on(&host, async {
            let agent = Agent::new(
                ScriptedModel::new()
                    .turn(|t| t.text("one"))
                    .turn(|t| t.text("two")),
            );
            let first = agent.start("first", &host.store);
            let busy = first.id();
            let control = first.control();
            first.outcome().await.unwrap();
            let second = agent.start("second", &host.store);
            let peer = second.id();
            second.outcome().await.unwrap();

            // Hold the first session between its RunEnd and the storage receipt.
            {
                let mut table = host.run_table();
                let turn = &mut table.entry(&busy).turn;
                turn.start(7, control);
                turn.stored(7);
                turn.end(7);
            }
            let finished = |call: &str, text| Wake {
                ended: LaterEnd {
                    call: call.to_owned(),
                    details: json!({"exit":0}),
                },
                text,
            };
            wake(
                &host,
                busy.clone(),
                finished("first", Some("done".into())),
                &out,
            );
            timeout(Duration::from_secs(3), async {
                loop {
                    let timeline = host.store.timeline(&busy.0).await.unwrap();
                    if timeline.iter().any(|entry| match entry {
                        Entry::Plugin { body, .. } => {
                            serde_json::from_str::<LaterEnd>(body)
                                .is_ok_and(|end| end.call == "first")
                        }
                        _ => false,
                    }) {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("first result was never stored");

            wake(&host, peer.clone(), finished("second", None), &out);
            let received =
                timeout(Duration::from_secs(3), async {
                    while let Some((response, _)) = rx.recv().await {
                        if let HostOut::Update(HostUpdate::CallEnded {
                            run,
                            ended,
                        }) = response
                            && run == peer
                        {
                            return ended.call;
                        }
                    }
                    panic!("host disconnected")
                })
                .await;
            host.run_table().entry(&busy).turn.finish(7);
            host.settled.notify_waiters();
            assert_eq!(
                received.expect("first session held up its peer"),
                "second"
            );
        });
    }

    #[test]
    fn steering_rejection_carries_only_the_failed_run_and_request() {
        let (_dir, host) = test_host();
        let (out, mut rx) = out_channel(&host);
        let run = RunId("missing-run".into());
        let sent = heiko_ui_state::RequestId::fresh();
        let event = WorkspaceEvent::Command(HostCommand::Say {
            run: run.clone(),
            text: "same text".into(),
            request: sent,
            model: ModelChoice::default(),
            images: Vec::new(),
            class_a: None,
        });
        handle_workspace_event(&host, event.clone(), &out, None);
        handle_workspace_event(&host, event, &out, None);
        let update = block_on(&host, async {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    let (out, _) = rx.recv().await.expect("steering result");
                    match out {
                        HostOut::Update(
                            update @ HostUpdate::SayFinished { .. },
                        ) => break update,
                        HostOut::Update(HostUpdate::Alert { .. }) => {
                            panic!("unscoped steering rejection")
                        }
                        _ => {}
                    }
                }
            })
            .await
            .expect("steering rejection")
        });
        assert!(matches!(
            &update,
            HostUpdate::SayFinished { run: rejected, request, error: Some(error) }
                if rejected == &run && *request == sent && !error.is_empty()
        ));
        let wire = crate::mirror::to_phones(&update).unwrap();
        assert_eq!(
            heiko_crdt::canonical::decode::<HostUpdate>(&wire).unwrap(),
            update
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn issue_edit_plugin_rejection_echoes_the_request() {
        let expected = heiko_ui_plugin::client_surface::OperationId::new();
        let (_dir, host) = test_host();
        let (out, mut rx) = out_channel(&host);
        handle_workspace_event(
            &host,
            WorkspaceEvent::Command(HostCommand::PluginAct {
                plugin: "missing-issues-plugin".into(),
                action: json!({"action": "edit", "issue": "is-1", "title": "Edited"}),
                setup_scope: None,
                request: Some(expected),
            }),
            &out,
            None,
        );
        assert!(matches!(
            recv_out(&host, &mut rx),
            HostOut::Update(HostUpdate::PluginActionFinished(heiko_ui_plugin::client_surface::PluginActionFinished{
                plugin, request, error: Some(error),
            })) if plugin == "missing-issues-plugin" && request == expected && error.contains("No plugin")
        ));
        let luau_reply = json!({"error":"cannot save"});
        assert_eq!(
            HostUpdate::plugin_action_error(&luau_reply).as_deref(),
            Some("cannot save")
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn push_record_while_unshown_is_buffered_until_run_view_arrives() {
        let (_dir, host) = test_host();

        let run = RunId("run-unshown-push".into());
        {
            let mut rt = host.run_table();
            rt.entry(&run).unshown = Some(Vec::new());
            host.unshown_count
                .store(rt.unshown_len(), std::sync::atomic::Ordering::Release);
        }

        let (out_tx, mut out_rx) = out_channel(&host);

        // Both a TurnStart event and a Push::Record (such as heiko-direnv's
        // Asked record) arrive while the run's RunView is still being built.
        let turn_start = RunEvent::TurnStart {
            run: run.clone(),
            turn: 1,
        };
        assert!(host.hold_unshown(&turn_start));

        let asked_body = json!({
            "kind": "asked",
            "repo": "rust-dev-tools.nix",
            "envrc": "use flake\n",
        });
        hosted::apply_push(
            &host,
            Push::Record {
                run: run.clone(),
                plugin: "heiko-direnv".into(),
                body: asked_body.clone(),
            },
            &out_tx,
        );

        // Nothing is emitted before HostUpdate::Run.
        assert!(
            out_rx.try_recv().is_err(),
            "buffered event and plugin record must wait for HostUpdate::Run"
        );

        // Once start_on finishes, HostUpdate::Run goes out, followed by the
        // buffered items in arrival order.
        let view = RunView::new(
            run.clone(),
            "Investigate listing data quality",
            "coder",
            "gpt-6-luna",
        );
        send_update(&out_tx, HostUpdate::Run(Box::new(view)));
        flush_unshown(&host, &run, &out_tx);

        assert!(matches!(
            out_rx.try_recv(),
            Ok((HostOut::Update(HostUpdate::Run(ref v)), _)) if v.id == run
        ));
        assert!(matches!(
            out_rx.try_recv(),
            Ok((
                HostOut::Streamed(RunEvent::TurnStart { run: ref id, turn: 1 }),
                _,
            )) if *id == run
        ));
        assert!(matches!(
            out_rx.try_recv(),
            Ok((
                HostOut::Update(HostUpdate::PluginRecord {
                    run: ref id,
                    ref plugin,
                    ref body,
                }),
                _,
            )) if *id == run && plugin == "heiko-direnv" && *body == asked_body
        ));
        assert!(out_rx.try_recv().is_err());

        // Subsequent Push::Record after flush is delivered immediately.
        let loaded_body = json!({ "kind": "loaded" });
        hosted::apply_push(
            &host,
            Push::Record {
                run: run.clone(),
                plugin: "heiko-direnv".into(),
                body: loaded_body.clone(),
            },
            &out_tx,
        );
        assert!(matches!(
            out_rx.try_recv(),
            Ok((
                HostOut::Update(HostUpdate::PluginRecord {
                    run: ref id,
                    ref plugin,
                    ref body,
                }),
                _,
            )) if *id == run && plugin == "heiko-direnv" && *body == loaded_body
        ));
    }

    #[test]
    fn phone_ui_edit_commit_fires_only_after_crdt_cbor_is_durable() {
        let (dir, host) = test_host_multi_thread();
        let (out_tx, _out_rx) = out_channel(&host);

        let crdt_path = dir.path().join("crdt.cbor");
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let commit = Commit::new(move |ok| {
            // At the exact instant Commit::confirm fires, `crdt.cbor` MUST
            // already be durably written on disk with the phone's edit.
            let persisted = ok.then(|| read_persisted_ui(&crdt_path)).flatten();
            let _ = done_tx.send((ok, persisted));
        });

        handle_workspace_event(
            &host,
            phone_ui_edit(1_000, "open"),
            &out_tx,
            Some(commit),
        );

        let (ok, persisted) = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("commit callback fired");
        assert!(ok, "shared UI edit commit must confirm once persisted");
        assert_eq!(persisted, Some(json!("open")));
    }

    #[test]
    fn phone_ui_edit_commit_rejects_when_crdt_save_fails_and_recovers_on_replay()
     {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let config = HostConfig {
            repository_list: data_dir.join("repositories.json"),
            ..test_host_config(dir.path())
        };
        let host = test_host_with_config(multi_thread_runtime(), config);
        let (out_tx, _out_rx) = out_channel(&host);
        let event = phone_ui_edit(2_000, "done");

        // Make the CRDT directory read-only so `save_crdt` fails.
        std::fs::set_permissions(
            &data_dir,
            std::fs::Permissions::from_mode(0o500),
        )
        .unwrap();

        let (commit, done_rx) = commit_sync();
        handle_workspace_event(&host, event.clone(), &out_tx, Some(commit));

        let ok = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("commit callback fired");
        assert!(!ok, "commit MUST reject when crdt.cbor cannot be persisted");
        assert!(
            !data_dir.join("crdt.cbor").exists(),
            "crdt.cbor must not exist after failed save"
        );

        // Restore write permissions and replay the same phone edit.
        std::fs::set_permissions(
            &data_dir,
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();

        let (commit2, done_rx2) = commit_sync();
        handle_workspace_event(&host, event, &out_tx, Some(commit2));

        let ok2 = done_rx2
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("replayed commit callback fired");
        assert!(ok2, "replayed edit must confirm once disk is writable");
        assert_eq!(
            read_persisted_ui(&data_dir.join("crdt.cbor")),
            Some(json!("done"))
        );
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    fn drive_consumes_host_wiring_and_wires_pushes_and_mirror() {
        use heiko_agent::agent::Agent;
        use heiko_testing::scripted::ScriptedModel;

        let dir = tempfile::tempdir().unwrap();
        let runtime = multi_thread_runtime();
        let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        let (host, wiring) = Host::with_agent_no_jobs(
            runtime,
            Agent::new(ScriptedModel::new()).name("coder"),
            store,
            test_host_config(dir.path()),
        )
        .unwrap();

        let (host, mut channels) = host.drive(wiring);
        // `HostChannels::mirrored` is non-optional and wired unconditionally.
        let _mirrored: crate::mirror::Mirrored = channels.mirrored;

        // Pushing through `host.pushes` reaches `channels.updates_rx`.
        let url = "https://example.invalid/oauth".to_owned();
        host.pushes.send(Push::OpenUrl(url.clone())).unwrap();

        let deadline =
            std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut saw_url = false;
        while std::time::Instant::now() < deadline {
            match channels.updates_rx.try_recv() {
                Ok((HostOut::OpenUrl(got), _)) if got == url => {
                    saw_url = true;
                    break;
                }
                Ok(_) => {}
                Err(_) => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
        }
        channels.closed.cancel();
        host.detach();
        assert!(saw_url, "HostWiring::pushed must be wired by Host::drive");
    }
}
