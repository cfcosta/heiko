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
use heiko_ui_state::workspace::RepoOperation;
use tokio::sync::{mpsc, oneshot};

use super::*;

mod create_confirmation;
mod events;
pub use create_confirmation::LocalEffectSession;
use events::handle_workspace_event;

/// What a running [`Host`] emits to its attached frontend (desktop Rune
/// [`Workspace`] or headless `heiko serve` mirror).
pub enum HostOut {
    Update(HostUpdate),
    Streamed(RunEvent),
    /// A plugin asked to steer an active run (`conversations::Ask::Steer`).
    Steer {
        run: RunId,
        text: String,
        done: oneshot::Sender<anyhow::Result<()>>,
    },
    /// A plugin asked to open a URL in the system browser (e.g., OAuth).
    OpenUrl(String),
    /// The Workspace screen asked to open a local terminal at `dir` (ADR 0078 §1).
    OpenTerminal {
        dir: PathBuf,
    },
    /// The Workspace screen asked to open a local editor at `dir` (and optional
    /// `file` or `.code-workspace`, ADR 0078 §1).
    OpenInEditor {
        dir: PathBuf,
        file: Option<PathBuf>,
    },
    /// A landing left conflicts on `main` (desktop may show an OS notice).
    ConflictsOnMain {
        main: RunId,
        repo: String,
        files: Vec<String>,
    },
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
    pub fn send_with_commit(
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
    /// Phone mirror channel (`heiko-phones`), if mirroring was wired.
    pub mirrored: Option<crate::mirror::Mirrored>,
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

fn spawn_host_alert_job<T, F>(
    host: &Arc<Host>,
    out: &OutTx,
    alert_title: &'static str,
    job: impl FnOnce(Arc<Host>) -> F + Send + 'static,
) where
    T: Send + 'static,
    F: Future<Output = anyhow::Result<T>> + Send + 'static,
{
    spawn_host_job(host, out, job, |_, _| {}, alert_handler(alert_title));
}

/// What a launch that could not start tells interfaces (issue #101):
/// the alert, and the launch's own failure, which frees its request to
/// be sent again.
fn launch_failed(
    host: &Arc<Host>,
    request: Option<String>,
) -> impl FnOnce(String, &OutTx) + Send + 'static {
    let host = Arc::downgrade(host);
    move |error, out| {
        if let Some(request) = request {
            if let Some(host) = host.upgrade() {
                host.release_request(&request);
            }
            send_update(
                out,
                HostUpdate::LaunchFailed {
                    request,
                    error: error.clone(),
                },
            );
        }
        send_alert(out, "Could not start the run", error);
    }
}

fn workspace_rejected(
    project: heiko_ui_plugin::ProjectId,
    operation: heiko_ui_state::project_workspace::WorkspaceOperation,
    request: Option<String>,
    title: &'static str,
) -> impl FnOnce(String, &OutTx) + Send + 'static {
    move |error, out| {
        if let Some(request) = request {
            send_update(
                out,
                HostUpdate::ProjectWorkspaceRejected {
                    project,
                    operation,
                    request,
                    error,
                },
            );
        } else {
            send_alert(out, title, error);
        }
    }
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
        // The hidden projects every interface was last told of: the
        // ones they had as they attached, at first.
        let mut hidden = host_weak
            .upgrade()
            .map(|host| host.crdt_state().hidden_projects);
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
            // A project listed again leaves every interface's hidden
            // set before the catalog that shows it: an interface marks
            // hidden what its set holds, whatever the catalog says.
            let now = host_weak
                .upgrade()
                .map(|host| host.crdt_state().hidden_projects);
            if now.is_some() && now != hidden {
                hidden.clone_from(&now);
                let delta = heiko_ui_state::class_a::ClassAState {
                    hidden_projects: now.unwrap_or_default(),
                    ..Default::default()
                };
                send_update(&out, HostUpdate::ClassADelta(Box::new(delta)));
            }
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
            Ok(Ok(repos)) => {
                SetupUpdate::Repos(repos.into_iter().map(repo_choice).collect())
            }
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

/// A repository on setup's list, not picked yet.
fn repo_choice(
    repo: heiko_ui_plugin::forge::ForgeRepo,
) -> crate::setup::RepoChoice {
    crate::setup::RepoChoice {
        name: repo.name,
        description: repo.description,
        branch: repo.branch,
        selected: false,
        available: true,
        remote_fingerprint: None,
        pushed_at: repo.pushed_at,
        remote: repo.remote,
    }
}

/// Messages a run never read, as the one it goes on with: their texts,
/// a paragraph each, and all their images.
fn joined(unread: Vec<Prompt>) -> Prompt {
    let text = unread
        .iter()
        .map(|prompt| prompt.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let images = unread
        .into_iter()
        .flat_map(|prompt| prompt.images)
        .collect();
    Prompt::new(text).images(images)
}

fn finish_say(
    out: &OutTx,
    run: &RunId,
    request: Option<&str>,
    error: Option<String>,
) {
    if let Some(request) = request {
        send_update(
            out,
            HostUpdate::SayFinished {
                run: run.clone(),
                request: request.to_owned(),
                error,
            },
        );
    }
}

fn reject_follow_ups(host: &Host, run: &RunId, out: &OutTx, error: &str) {
    for prompt in host.clear_follow_ups(run) {
        finish_say(out, run, prompt.request.as_deref(), Some(error.to_owned()));
    }
}

/// Goes on with `run`, a finished chat, on `prompt`: it shows first,
/// so it comes before what the run does, and is taken back if the run
/// cannot go on.
fn go_on(
    host: &Arc<Host>,
    run: &RunId,
    prompt: &Prompt,
    model: &ModelChoice,
    mut requests: Vec<String>,
    out: &OutTx,
) {
    let (job_run, job_prompt, job_model) =
        (run.clone(), prompt.clone(), model.clone());
    let (run, failed_run) = (run.clone(), run.clone());
    let finisher = host.clone();
    requests.extend(prompt.request.iter().cloned());
    let failed_requests = requests.clone();
    let starting_out = out.clone();
    spawn_host_job(
        host,
        out,
        async move |host| {
            // An interface can request the image as soon as it sees Resumed.
            host.keep_uploads(&job_prompt.images).await;
            send_update(
                &starting_out,
                HostUpdate::Resumed {
                    run: job_run.clone(),
                    prompt: job_prompt.text.clone(),
                    model: job_model.clone(),
                    pictures: job_prompt
                        .images
                        .iter()
                        .map(Picture::of)
                        .collect(),
                },
            );
            host.resume(&job_run, job_prompt, &job_model).await?;
            for request in requests {
                finish_say(&starting_out, &job_run, Some(&request), None);
            }
            host.finish_starting_say(&job_run);
            // A message opens a closed conversation again unless a newer
            // `CloseRun` won in the Class A CRDT.
            if host.crdt_state().is_closed(&job_run) != Some(true) {
                let _ = host.set_closed(&job_run, false).await;
            }
            Ok(host.starting_of(&job_run, &job_model).await)
        },
        move |starting, out| {
            for (plugin, body) in starting {
                let run = run.clone();
                send_update(out, HostUpdate::PluginFold { run, plugin, body });
            }
        },
        move |error, out| {
            reject_follow_ups(&finisher, &failed_run, out, &error);
            send_update(out, HostUpdate::ResumeFailed(failed_run.clone()));
            if failed_requests.is_empty() {
                send_alert(out, "Could not go on with the run", error);
            } else {
                for request in failed_requests {
                    finish_say(
                        out,
                        &failed_run,
                        Some(&request),
                        Some(error.clone()),
                    );
                }
            }
        },
    );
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
    let model = host
        .session_of(run)
        .choice
        .map_or_else(|| host.default_model(), |choice| choice.model.clone());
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

/// Emits what a drain of a run's landing queue did (ADR 0024).
pub(super) fn show_drain(host: &Arc<Host>, report: DrainReport, out: &OutTx) {
    let DrainReport {
        main,
        repo,
        landed,
        failed,
        resolve,
        notify,
        queue,
        conflicts,
    } = report;
    let has_landed = !landed.is_empty();
    for (run, landing) in landed {
        send_update(
            out,
            HostUpdate::Landed {
                run,
                landing: Ok(landing),
            },
        );
    }
    for (run, error) in failed {
        send_update(
            out,
            HostUpdate::Landed {
                run,
                landing: Err(error),
            },
        );
    }
    send_update(
        out,
        HostUpdate::LandingQueue {
            main: main.clone(),
            queue,
            conflicts,
        },
    );
    if has_landed {
        host.catalog_changed();
    }
    if let Some(files) = notify {
        let _ = out.send(HostOut::ConflictsOnMain {
            main: main.clone(),
            repo,
            files,
        });
    }
    if let Some(prompt) = resolve {
        resolve_main(host, &main, prompt, out);
    }
}

/// Tells `run` that a command it left running ended: read in its turn if
/// one is going, else in one heiko starts. The message is heiko's: stored
/// so before the run reads it. When it tells of a call's later end, the
/// interfaces draw the end in that call's row and the message nowhere; a
/// wake with no message only tells them of the end. Wakes go one at a
/// time: a second end that comes while the first starts a turn is read
/// in that turn, not refused as a second start.
fn wake(
    host: &Arc<Host>,
    run: RunId,
    heiko_ui_plugin::Wake { text, ended }: heiko_ui_plugin::Wake,
    out: &OutTx,
) {
    let told = out.clone();
    spawn_host_job(
        host,
        out,
        async move |host| {
            let _one_at_a_time = host.waking.lock().await;
            host.record_heiko_message(&run, text.as_deref(), ended.as_ref())
                .await?;
            let Some(text) = text else {
                if let Some(ended) = ended {
                    send_update(
                        &told,
                        HostUpdate::CallEnded {
                            run,
                            ended,
                            text: None,
                            turn: false,
                        },
                    );
                }
                return Ok(());
            };
            match host.steer(&run, &text).await? {
                Delivery::Steered => send_update(
                    &told,
                    match ended {
                        Some(ended) => HostUpdate::CallEnded {
                            run,
                            ended,
                            text: Some(text),
                            turn: false,
                        },
                        None => HostUpdate::Steered {
                            run,
                            text,
                            request: None,
                        },
                    },
                ),
                Delivery::GoOn => {
                    send_update(
                        &told,
                        match ended {
                            Some(ended) => HostUpdate::CallEnded {
                                run: run.clone(),
                                ended,
                                text: Some(text.clone()),
                                turn: true,
                            },
                            None => HostUpdate::HeikoTurn {
                                run: run.clone(),
                                prompt: text.clone(),
                            },
                        },
                    );
                    let choice = host.choice_of(&run);
                    if let Err(error) =
                        host.resume_recorded(&run, &text, &choice).await
                    {
                        send_update(&told, HostUpdate::ResumeFailed(run));
                        send_alert(
                            &told,
                            "Could not wake the run",
                            format!("{error:#}"),
                        );
                    }
                }
                // A run that landed or was dropped hears nothing.
                Delivery::ToCaller { .. } => {}
            }
            Ok(())
        },
        |(), _| {},
        |_, _| {},
    );
}

/// Runs `job`, which drains a main chat's queue, on the host, then emits
/// what it did; a failure is an alert titled `failed`.
fn drain_on_host<F>(
    host: &Arc<Host>,
    out: &OutTx,
    job: impl FnOnce(Arc<Host>) -> F + Send + 'static,
    failed: &'static str,
) where
    F: Future<Output = anyhow::Result<DrainReport>> + Send + 'static,
{
    let shower = host.clone();
    spawn_host_job(
        host,
        out,
        job,
        move |report, out| show_drain(&shower, report, out),
        alert_handler(failed),
    );
}

/// Starts heiko's turn on `main` resolving its conflicts with `prompt`.
fn resolve_main(host: &Arc<Host>, main: &RunId, prompt: String, out: &OutTx) {
    let shower = host.clone();
    let failed_main = main.clone();
    heiko_turn(
        host,
        main,
        prompt,
        async move |host, run, prompt| {
            host.start_resolving(&run, &prompt).await
        },
        "Could not start resolving the conflicts",
        move |out| {
            drain_on_host(
                &shower,
                out,
                async move |host| host.resolving_failed(&failed_main).await,
                "Could not check main for conflicts",
            );
        },
        out,
    );
}

/// Starts a turn of `run` that heiko asks for, with `prompt`.
pub(super) fn heiko_turn<F>(
    host: &Arc<Host>,
    run: &RunId,
    prompt: String,
    start: impl FnOnce(Arc<Host>, RunId, String) -> F + Send + 'static,
    failed: &str,
    then_failed: impl FnOnce(&OutTx) + Send + 'static,
    out: &OutTx,
) where
    F: Future<Output = anyhow::Result<()>> + Send + 'static,
{
    send_update(
        out,
        HostUpdate::HeikoTurn {
            run: run.clone(),
            prompt: prompt.clone(),
        },
    );
    let (job_run, failed_run, failed) =
        (run.clone(), run.clone(), failed.to_owned());
    spawn_host_job(
        host,
        out,
        move |host| start(host, job_run, prompt),
        |(), _| {},
        move |error, out| {
            send_update(out, HostUpdate::ResumeFailed(failed_run));
            send_alert(out, failed, error);
            then_failed(out);
        },
    );
}

/// Answers what a plugin's host half asked of the conversations (ADR 0037).
fn answer(host: &Arc<Host>, ask: conversations::Ask, out: &OutTx) {
    match ask {
        conversations::Ask::MakeRepo { kind, name, done } => {
            let done = Answer::new(done);
            let failed = done.clone();
            spawn_host_job(
                host,
                out,
                async move |host| {
                    let repo = host.make_repo(&kind, &name).await?;
                    let project = host.record_for_repository(&repo.id)?.project;
                    host.catalog_changed();
                    Ok(heiko_ui_plugin::CreatedRepo {
                        id: repo.id,
                        name: repo.name,
                        project,
                    })
                },
                move |created, _| done.send(Ok(created)),
                move |error, _| failed.send(Err(anyhow::anyhow!(error))),
            );
        }
        conversations::Ask::ChatIn { repo, done } => {
            let done = Answer::new(done);
            let failed = done.clone();
            spawn_host_job(
                host,
                out,
                async move |host| {
                    let record = host.record_for_repository(&repo)?;
                    host.new_conversation_with_record(record).await
                },
                move |view, out| {
                    let id = view.id.clone();
                    send_update(out, HostUpdate::Run(Box::new(view)));
                    done.send(Ok(id));
                },
                move |error, _| failed.send(Err(anyhow::anyhow!(error))),
            );
        }
        conversations::Ask::Chat { repo, run, done } => {
            let done = Answer::new(done);
            let failed = done.clone();
            spawn_host_job(
                host,
                out,
                async move |host| {
                    host.conversation_for(&repo, run.as_deref()).await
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
            let done = Answer::new(done);
            let failed = done.clone();
            let starter = host.clone();
            let run = RunId(turn.run.as_str().into());
            spawn_host_job(
                host,
                out,
                async move |host| {
                    if !host.wakeable(&run).await? {
                        anyhow::bail!("{} takes no more messages", run.0);
                    }
                    Ok(run)
                },
                move |chat, out| {
                    send_update(
                        out,
                        match turn.by {
                            heiko_ui_plugin::By::Heiko => {
                                HostUpdate::HeikoTurn {
                                    run: chat.clone(),
                                    prompt: turn.text.clone(),
                                }
                            }
                            heiko_ui_plugin::By::Person => {
                                HostUpdate::Event(RunEvent::Steered {
                                    run: chat.clone(),
                                    text: turn.text.clone(),
                                    request: None,
                                })
                            }
                        },
                    );
                    start_turn(&starter, chat, turn, done, out);
                },
                move |error, _| failed.send(Err(anyhow::anyhow!(error))),
            );
        }
        conversations::Ask::Wake { run, text, done } => {
            wake_chat(host, run, text, done, out);
        }
        conversations::Ask::Start {
            repo,
            text,
            issue,
            done,
        } => {
            start_for_plugin(host, repo, text, issue, Answer::new(done), out);
        }
        conversations::Ask::Steer { run, text, done } => {
            let _ = out.send(HostOut::Steer { run, text, done });
        }
    }
}

/// Starts a chat in `repo` on the person's `text`, using the host's default
/// model choice, on the issue `issue` or a new one, then answers its id.
fn start_for_plugin(
    host: &Arc<Host>,
    repo: String,
    text: String,
    issue: Option<String>,
    done: Answer<RunId>,
    out: &OutTx,
) {
    let model = host.default_choice();
    let (titler, prompt, failed) = (host.clone(), text.clone(), done.clone());
    spawn_host_job(
        host,
        out,
        async move |host| {
            host.start_on(Prompt::new(text), &model, &repo, issue).await
        },
        move |view, out| {
            let run = view.id.clone();
            send_update(out, HostUpdate::Run(Box::new(view)));
            flush_unshown(&titler, &run, out);
            done.send(Ok(run.clone()));
            title_in_background(&titler, &run, &prompt, out);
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
    let (checked, starter) = (run.clone(), host.clone());
    let (failed, started) = (answer.clone(), answer.clone());
    spawn_host_job(
        host,
        out,
        async move |host| {
            Ok(if host.is_running(&checked) {
                Waking::Busy
            } else if host.wakeable(&checked).await? {
                Waking::Started
            } else {
                Waking::Gone
            })
        },
        move |waking, out| {
            if waking != Waking::Started {
                answer.send(Ok(waking));
                return;
            }
            send_update(
                out,
                HostUpdate::HeikoTurn {
                    run: run.clone(),
                    prompt: text.clone(),
                },
            );
            let failed_run = run.clone();
            let answered = started.clone();
            spawn_host_job(
                &starter,
                out,
                async move |host| {
                    let choice = host.choice_of(&run);
                    host.resume_by_heiko(&run, &text, &choice).await
                },
                move |(), _| answered.send(Ok(Waking::Started)),
                move |error, out| {
                    send_update(out, HostUpdate::ResumeFailed(failed_run));
                    started.send(Err(anyhow::anyhow!(error)));
                },
            );
        },
        move |error, _| failed.send(Err(anyhow::anyhow!(error))),
    );
}

/// Starts `turn` on `chat`, then answers.
fn start_turn(
    host: &Arc<Host>,
    chat: RunId,
    turn: heiko_ui_plugin::Turn,
    done: Answer,
    out: &OutTx,
) {
    let failed = done.clone();
    let (failed_run, by) = (chat.clone(), turn.by);
    let effort = Effort::parse(&turn.effort).unwrap_or(Effort::Medium);
    let choice = ModelChoice::new(turn.model.clone(), effort);
    spawn_host_job(
        host,
        out,
        async move |host| match turn.by {
            heiko_ui_plugin::By::Heiko => {
                host.resume_by_heiko(&chat, &turn.text, &choice).await
            }
            heiko_ui_plugin::By::Person => {
                host.resume(&chat, &turn.text, &choice).await
            }
        },
        move |(), _| done.send(Ok(())),
        move |error, out| {
            if by == heiko_ui_plugin::By::Heiko {
                send_update(out, HostUpdate::ResumeFailed(failed_run));
            }
            failed.send(Err(anyhow::anyhow!(error)));
        },
    );
}

/// Persists `crdt.cbor` in a tracked host job, optionally followed by saving
/// closed runs (`projects.json`) or interface state (`ui.json`). Confirms
/// `commit` only if every requested save succeeds.
fn save_crdt_bg(
    host: &Arc<Host>,
    save_list: bool,
    save_ui: bool,
    commit: Option<Commit>,
) {
    let counted = host.job();
    host.spawn(async move |host| {
        let _counted = counted;
        let mut ok = true;
        if let Err(error) = host.save_crdt().await {
            eprintln!("heiko-ui: cannot save CRDT state: {error:#}");
            ok = false;
        }
        if save_list && let Err(error) = host.save_list().await {
            eprintln!("heiko-ui: cannot save closed runs: {error:#}");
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

/// Updates repository `name` on the host, saying so in the status bar.
pub(super) fn update_in_background(
    host: &Arc<Host>,
    name: &str,
    asked: bool,
    request: Option<(RepoOperation, Option<Commit>)>,
    out: &OutTx,
) {
    {
        let mut cat = host.catalog_state();
        if let Some((scope, _)) = request.as_ref()
            && !cat.list.admits_repo_operation(name, scope)
        {
            drop(cat);
            finish_repo_operation(
                out,
                request,
                Some("The repository changed before it could be updated."),
            );
            return;
        }
        if cat.updating.iter().any(|repo| repo == name) {
            drop(cat);
            finish_repo_operation(
                out,
                request,
                Some("An update is already in progress."),
            );
            return;
        }
        cat.updating.push(name.to_owned());
    }
    host.catalog_changed();
    let counted = host.job();
    let job = {
        let name = name.to_owned();
        let scope = request.as_ref().map(|(scope, _)| scope.clone());
        host.spawn(async move |updater| {
            let result =
                updater.update_repo_with_scope(&name, scope.as_ref()).await;
            updater
                .catalog_state()
                .updating
                .retain(|repo| *repo != name);
            let summary = match &result {
                Ok(updated) if updated.changed() => format!(
                    "{name} updated to {}",
                    updated.after.get(..7).unwrap_or(&updated.after)
                ),
                Ok(_) => format!("{name} is up to date"),
                Err(_) => format!("{name} was not updated"),
            };
            updater.catalog_state().last_update = Some(summary);
            updater.catalog_changed();
            result.map(drop)
        })
    };
    let name = name.to_owned();
    let out = out.clone();
    host.runtime.spawn(async move {
        let _counted = counted;
        let Ok(result) = job.await else {
            return;
        };
        if request.is_some() {
            let error = result.err().map(|error| {
                eprintln!("heiko-ui: could not update {name}: {error:#}");
                "Could not update this repository."
            });
            finish_repo_operation(&out, request, error);
        } else if let (true, Err(error)) = (asked, result) {
            send_alert(
                &out,
                format!("Could not update {name}"),
                format!("{error:#}"),
            );
        }
    });
}

fn finish_repo_operation(
    out: &OutTx,
    request: Option<(RepoOperation, Option<Commit>)>,
    error: Option<&'static str>,
) {
    if let Some((scope, commit)) = request {
        send_update(
            out,
            HostUpdate::RepositoryFinished {
                scope,
                error: error.map(str::to_owned),
            },
        );
        if let Some(commit) = commit {
            commit.confirm();
        }
    }
}

fn modify_repo_in_background(
    host: &Arc<Host>,
    out: &OutTx,
    name: String,
    destination: Option<ProjectId>,
    scope: Option<RepoOperation>,
    commit: Option<Commit>,
) {
    let title = if destination.is_some() {
        "Could not move the repository"
    } else {
        "Could not remove the repository"
    };
    spawn_host_job(
        host,
        out,
        async move |host| {
            let result = match destination {
                Some(project) => {
                    host.move_repo_with_scope(&name, &project, scope.as_ref())
                        .await
                }
                None => {
                    host.remove_repo_with_scope(&name, scope.as_ref()).await
                }
            };
            host.catalog_changed();
            if scope.is_none() {
                result?;
                Ok((scope, None))
            } else {
                let error = result.err().map(|error| {
                    eprintln!("heiko-ui: {title} {name}: {error:#}");
                    title
                });
                Ok((scope, error))
            }
        },
        move |(scope, error), out| {
            if let Some(scope) = scope {
                finish_repo_operation(out, Some((scope, commit)), error);
            } else if let Some(commit) = commit {
                commit.confirm();
            }
        },
        alert_handler(title),
    );
}

/// Drains every main chat's queue on the host, as heiko starts, and shows
/// each.
fn drain_all_in_background(host: &Arc<Host>, out: &OutTx) {
    let counted = host.job();
    let job = host.spawn(async move |drainer| drainer.drain_all().await);
    let host_ref = host.clone();
    let out = out.clone();
    host.runtime.spawn(async move {
        let _counted = counted;
        let Ok(reports) = job.await else {
            return;
        };
        for report in reports {
            show_drain(&host_ref, report, &out);
        }
    });
}

/// Finishes what the last heiko left as it closed (`Host::recover`) on
/// the host, then brings in what changed upstream while it was closed.
fn recover_in_background(host: &Arc<Host>, slots: Vec<RepoSlot>, out: &OutTx) {
    if !slots.is_empty() {
        host.catalog_changed();
    }
    let counted = host.job();
    let job = host.spawn(async move |recoverer| recoverer.recover().await);
    let host_ref = host.clone();
    let out = out.clone();
    host.runtime.spawn(async move {
        let _counted = counted;
        let finished = match job.await {
            Ok(Ok(finished)) => finished,
            Ok(Err(error)) => {
                eprintln!("heiko-ui: cannot finish what heiko left: {error:#}");
                Vec::new()
            }
            Err(error) => {
                eprintln!("heiko-ui: cannot finish what heiko left: {error}");
                Vec::new()
            }
        };
        for record in finished {
            send_update(&out, HostUpdate::LandingFinished(record));
        }
        drain_all_in_background(&host_ref, &out);
        host_ref.notify_all_project_megamerges();
        for slot in slots.iter().filter(|slot| slot.local.is_none()) {
            update_in_background(&host_ref, &slot.name, false, None, &out);
        }
    });
}

/// Starts a run with `start` on the host, then shows it and has its
/// title written; a failure is an alert titled `failed`.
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

fn start_on_host<F>(
    host: &Arc<Host>,
    prompt: &str,
    fork_request: Option<String>,
    start: impl FnOnce(Arc<Host>) -> F + Send + 'static,
    failed: impl FnOnce(String, &OutTx) + Send + 'static,
    out: &OutTx,
    commit: Option<Commit>,
) where
    F: Future<Output = anyhow::Result<RunView>> + Send + 'static,
{
    let (titler, prompt) = (host.clone(), prompt.to_owned());
    spawn_host_job(
        host,
        out,
        start,
        move |mut view, out| {
            if let Some(commit) = commit {
                commit.confirm();
            }
            let run = view.id.clone();
            view.fork_request = fork_request;
            send_update(out, HostUpdate::Run(Box::new(view)));
            flush_unshown(&titler, &run, out);
            title_in_background(&titler, &run, &prompt, out);
        },
        failed,
    );
}

impl Host {
    /// Starts the pure-Tokio host event loop without any UI-toolkit dependency.
    ///
    /// Returns the shared [`Arc<Host>`] and [`HostChannels`] (`events_tx` in,
    /// `updates_rx` out, optional `mirrored`, and `closed` cancellation token).
    pub fn drive(
        mut self,
        mut events: mpsc::UnboundedReceiver<RunEvent>,
    ) -> (Arc<Host>, HostChannels) {
        let mirrored = self.mirrored.take();
        let asked = self.asked.take();
        let woken = self.woken.take();
        let pushed = self.pushed.take();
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
        super::megamerge::spawn_megamerge_workers(
            &host,
            &out_tx,
            closed.clone(),
        );

        // Forward live PullRequest broadcasts (partial merges, push errors,
        // keep-pushing updates) to attached UI loops (issues #3, #28, #33).
        {
            let mut pr_rx = host.pr_update_tx.subscribe();
            let out = out_tx.clone();
            let closed = closed.clone();
            host.runtime.spawn(async move {
                loop {
                    tokio::select! {
                        biased;
                        () = closed.cancelled() => return,
                        msg = pr_rx.recv() => match msg {
                            Ok((run, pr)) => {
                                if out
                                    .send(HostOut::Update(HostUpdate::PullRequest {
                                        run,
                                        pr: Box::new(pr),
                                    }))
                                    .is_err()
                                {
                                    return;
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                        }
                    }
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
                    let (runs, workspaces) = {
                        let mut dirty =
                            host.keep_push_dirty.lock().expect("not poisoned");
                        (
                            std::mem::take(&mut dirty.runs),
                            std::mem::take(&mut dirty.workspaces),
                        )
                    };
                    let mut targets: std::collections::HashSet<RunId> = runs;
                    for ws in workspaces {
                        if let Some(run) = host.run_in(&ws) {
                            targets.insert(run);
                        }
                    }
                    for run in targets {
                        // The run committed: say where it is now, so its
                        // validation is read against it (ADR 0082).
                        if let Ok(heads) = host.run_heads(&run).await {
                            send_update(
                                &out,
                                HostUpdate::RunHeads {
                                    run: run.clone(),
                                    heads,
                                },
                            );
                        }
                        if !host.keeps_pushing(&run) {
                            continue;
                        }
                        match host.push_later_commits(&run).await {
                            Ok(true) => {
                                ensure_pr_watcher(&host, run, out.clone());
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

        // Load past runs and shipped PR sets from SQLite, and start
        // lifecycle-scoped PR watchers for all non-merged restored sets (#17).
        {
            let history = host.spawn(async move |host| {
                let runs = host.history().await?;
                let shipped = host.restore_shipped_pull_requests().await;
                anyhow::Ok((runs, shipped))
            });
            let out = out_tx.clone();
            let host_watch = host.clone();
            host.runtime.spawn(async move {
                match history.await {
                    Ok(Ok((runs, shipped))) => {
                        send_update(&out, HostUpdate::History(runs));
                        for (run, pr) in shipped {
                            let should_watch =
                                !pr.all_merged() && pr.total_prs() > 0;
                            if should_watch
                                && let Ok(heads) =
                                    host_watch.run_heads(&run).await
                            {
                                send_update(
                                    &out,
                                    HostUpdate::RunHeads {
                                        run: run.clone(),
                                        heads,
                                    },
                                );
                            }
                            send_update(
                                &out,
                                HostUpdate::PullRequest {
                                    run: run.clone(),
                                    pr: Box::new(pr),
                                },
                            );
                            if should_watch {
                                ensure_pr_watcher(
                                    &host_watch,
                                    run,
                                    out.clone(),
                                );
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

        // Recover unfinished work and update remote repos in the background.
        let slots = host.catalog_state().repos.clone();
        recover_in_background(&host, slots, &out_tx);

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
        if let Some(mut asked) = asked {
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

        // Background command wake notifications.
        if let Some(mut woken) = woken {
            let (host_weak, out, closed) =
                (Arc::downgrade(&host), out_tx.clone(), closed.clone());
            host.runtime.spawn(async move {
                while let Some((name, woke)) =
                    recv_until_closed(&mut woken, &closed).await
                {
                    let Some(host) = host_weak.upgrade() else {
                        return;
                    };
                    let Some(run) = host.run_in(&name) else {
                        continue;
                    };
                    wake(&host, run, woke, &out);
                }
            });
        }

        // Plugin host-half pushes.
        if let Some(mut pushed) = pushed {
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

        // Agent RunEvent stream.
        {
            let (host_ref, out, closed) =
                (host.clone(), out_tx, closed.clone());
            host.runtime.spawn(async move {
                while let Some(event) =
                    recv_until_closed(&mut events, &closed).await
                {
                    if heiko_ui_state::workspace::is_streaming_delta(&event) {
                        if !host_ref.hold_unshown(&event)
                            && out.send(HostOut::Streamed(event)).is_err()
                        {
                            break;
                        }
                        continue;
                    }
                    if let RunEvent::RunEnd { run, .. } = &event {
                        host_ref.catalog_changed();
                        if !host_ref.is_sub_agent(run) {
                            let run_for_mm = run.clone();
                            let counted = host_ref.job();
                            host_ref.spawn(async move |drainer| {
                                let _counted = counted;
                                if let Err(error) = drainer
                                    .drain_queued_workspace_routes_for_run(
                                        &run_for_mm,
                                    )
                                    .await
                                {
                                    eprintln!(
                                        "heiko-ui: cannot drain queued Workspace route for {}: {error:#}",
                                        run_for_mm.0
                                    );
                                }
                                if let Some(proj) =
                                    drainer.project_of_run(&run_for_mm).await
                                {
                                    drainer.notify_project_megamerge(&proj);
                                }
                            });
                        }
                    }
                    if let RunEvent::TurnEnd { run, .. } = &event
                        && host_ref.keeps_pushing(run)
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
                    let steered = match &event {
                        RunEvent::Steered { run, text, request } => host_ref
                            .steer_read_request(run, text, request.as_deref())
                            .filter(|prompt| !prompt.images.is_empty())
                            .map(|prompt| HostUpdate::Pictures {
                                run: run.clone(),
                                pictures: prompt
                                    .images
                                    .iter()
                                    .map(Picture::of)
                                    .collect(),
                            }),
                        _ => None,
                    };
                    let (is_sub_agent, has_lane) = match &event {
                        RunEvent::RunEnd { run, .. } => {
                            let sub = host_ref.is_sub_agent(run);
                            let lane = !sub && host_ref.has_lane(run);
                            (sub, lane)
                        }
                        _ => (false, false),
                    };
                    let sub_agent_ended = match &event {
                        RunEvent::RunEnd { run, stop, .. } if is_sub_agent => {
                            Some((
                                run.clone(),
                                host_ref.take_unread(run),
                                *stop == StopReason::Cancelled,
                            ))
                        }
                        _ => None,
                    };
                    let mut cancelled_steers = None;
                    let unread = match &event {
                        RunEvent::RunEnd { .. } if is_sub_agent => None,
                        RunEvent::RunEnd { run, stop, .. } => {
                            let unread = host_ref.take_unread(run);
                            if *stop == StopReason::Cancelled {
                                reject_follow_ups(&host_ref, run, &out, "The run was cancelled");
                                cancelled_steers = Some((run.clone(), unread));
                                None
                            } else if !unread.is_empty() {
                                let requests = unread.iter().filter_map(|prompt| prompt.request.clone()).collect();
                                Some((
                                    run.clone(),
                                    joined(unread),
                                    host_ref.choice_of(run),
                                    requests,
                                ))
                            } else {
                                host_ref.take_next_follow_up(run).map(
                                    |(prompt, model)| {
                                        (run.clone(), prompt, model, Vec::new())
                                    },
                                )
                            }
                        }
                        _ => None,
                    };
                    // A run whose sub-agents wait in its queue lands them
                    // once its turn ends (ADR 0026).
                    let main_ended = match &event {
                        RunEvent::RunEnd { run, stop, .. } if has_lane => {
                            Some((run.clone(), *stop == StopReason::Cancelled))
                        }
                        _ => None,
                    };
                    if let RunEvent::RunEnd { run, .. } = &event
                        && !is_sub_agent
                    {
                        host_ref.watch_idle(run);
                    }
                    let chat_ended = match &event {
                        RunEvent::RunEnd {
                            run,
                            stop: StopReason::Stop,
                            ..
                        } if !is_sub_agent => Some(run.clone()),
                        _ => None,
                    };
                    let sub_agent_started = match &event {
                        RunEvent::RunStart {
                            run,
                            parent: Some(_),
                            ..
                        } => host_ref
                            .sub_agent_initial_title(run)
                            .map(|(title, explicit)| {
                                (run.clone(), title, explicit)
                            }),
                        _ => None,
                    };
                    let held = host_ref.hold_unshown(&event);
                    if !held && out.send(HostOut::Streamed(event)).is_err() {
                        break;
                    }
                    if let Some((run, title, explicit)) = sub_agent_started {
                        if !held {
                            send_update(
                                &out,
                                HostUpdate::Titled {
                                    run: run.clone(),
                                    title: title.clone(),
                                },
                            );
                        }
                        if explicit {
                            host_ref.spawn(async move |writer| {
                                let _ =
                                    writer.store.set_title(&run.0, &title).await;
                            });
                        }
                    }
                    if let Some(pictures) = steered {
                        send_update(&out, pictures);
                    }
                    if let Some(stopped) = stopped {
                        send_update(&out, HostUpdate::Stopped(stopped));
                    }
                    if let Some((run, text, model, requests)) = unread {
                        go_on(&host_ref, &run, &text, &model, requests, &out);
                    }
                    if let Some((run, unread)) = cancelled_steers {
                        for prompt in unread {
                            finish_say(&out, &run, prompt.request.as_deref(), Some("The run stopped before reading this message".into()));
                        }
                    }
                    if let Some((child, unread, cancelled)) = sub_agent_ended {
                        let (requests, texts): (Vec<_>, Vec<_>) = unread.into_iter()
                            .map(|prompt| (prompt.request, prompt.text)).unzip();
                        let requests: Vec<String> = requests.into_iter().flatten().collect();
                        if cancelled {
                            for request in &requests {
                                finish_say(&out, &child, Some(request), Some("The run stopped before reading this message".into()));
                            }
                        }
                        let job_child = child.clone();
                        let failed_child = child.clone();
                        let failed_requests = requests.clone();
                        let shower = host_ref.clone();
                        spawn_host_job(
                            &host_ref,
                            &out,
                            async move |host| host.sub_agent_ended(&job_child, texts).await,
                            move |report, out| {
                                show_drain(&shower, report, out);
                                if !cancelled {
                                    for request in requests {
                                        finish_say(out, &child, Some(&request), None);
                                    }
                                }
                            },
                            move |error, out| {
                                if !cancelled {
                                    for request in failed_requests {
                                        finish_say(out, &failed_child, Some(&request), Some(error.clone()));
                                    }
                                }
                                send_alert(out, "Could not land the sub-agent's work", error);
                            },
                        );
                    }
                    if let Some((main, stopped)) = main_ended {
                        drain_on_host(
                            &host_ref,
                            &out,
                            async move |host| {
                                if stopped {
                                    host.main_turn_stopped(&main).await
                                } else {
                                    host.main_turn_ended(&main).await
                                }
                            },
                            "Could not land what waits on the run",
                        );
                    }
                    if let Some(chat) = chat_ended {
                        let shower = host_ref.clone();
                        spawn_host_job(
                            &host_ref,
                            &out,
                            async move |host| host.land_itself(&chat).await,
                            move |record, out| {
                                if let Some(record) = record {
                                    send_update(
                                        out,
                                        HostUpdate::LandedItself(record),
                                    );
                                    shower.catalog_changed();
                                }
                            },
                            |error, _| {
                                eprintln!(
                                    "heiko-ui: a chat could not land by \
                                     itself: {error}"
                                );
                            },
                        );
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
        let stamp = heiko_crdt::dot::Hlc::new(ts, 0, phone_replica);
        let mut delta = heiko_ui_state::class_a::ClassAState::new();
        delta.set_ui(
            "todo",
            "filter",
            Some(json!(value)),
            phone_replica,
            stamp,
        );
        WorkspaceEvent::Ui {
            event: heiko_ui_plugin::UiEvent {
                plugin: "todo".into(),
                key: "filter".into(),
                value: Some(json!(value)),
            },
            class_a: Some(heiko_ui_state::workspace::ClassAStamp::new(
                stamp,
                Some(delta),
            )),
        }
    }

    fn read_persisted_ui(path: &Path) -> Option<serde_json::Value> {
        let bytes = std::fs::read(path).ok()?;
        let persisted: heiko_ui_state::class_a::PersistedClassA =
            heiko_crdt::canonical::decode(&bytes).ok()?;
        persisted
            .state
            .ui
            .get(&("todo".to_owned(), "filter".to_owned()))
            .cloned()
            .flatten()
    }

    #[test]
    fn client_repository_add_host_replies_for_one_clone_attempt() {
        let (_dir, host) = test_host();
        let project = ProjectId::from("third-project");
        host.catalog_state().list.projects.push(
            crate::host::config::ListedProject {
                id: project.clone(),
                name: "Third project".into(),
                repos: Vec::new(),
                hidden: false,
            },
        );
        let request = uuid::Uuid::new_v4();
        let event = WorkspaceEvent::CloneRepos {
            repos: vec!["team/library".into()],
            into: AddTo::Project(project.clone()),
            request: Some(request),
        };
        let (out, mut rx) = out_channel(&host);
        let (commit, delivered) = commit_oneshot();
        handle_workspace_event(&host, event.clone(), &out, Some(commit));
        handle_workspace_event(&host, event, &out, None);
        let (started, finished, delivered) = block_on(&host, async {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                (
                    rx.recv().await.unwrap().0,
                    rx.recv().await.unwrap().0,
                    delivered.await.unwrap(),
                )
            })
            .await
            .unwrap()
        });
        for (event, pending) in [(started, true), (finished, false)] {
            let HostOut::Update(HostUpdate::Setup(
                SetupUpdate::CloneForProject {
                    project: target,
                    clone,
                    request: Some(id),
                },
            )) = event
            else {
                panic!("expected a scoped clone reply");
            };
            assert_eq!(target, project);
            assert_eq!(id, request);
            assert_eq!(clone.name, "team/library");
            if pending {
                assert!(matches!(
                    clone.state,
                    heiko_ui_state::setup::CloneState::Cloning { .. }
                ));
            } else {
                assert!(matches!(
                    clone.state,
                    heiko_ui_state::setup::CloneState::Failed(_)
                ));
            }
        }
        assert!(delivered);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn client_repository_rows_host_refuses_a_removed_destination_and_stale_owner()
     {
        use crate::host::config::{Listed, ListedProject};
        let (dir, host) = test_host();
        let repository = heiko_ui_plugin::RepoId("stable-identity".into());
        let owner = ProjectId::from("source-team");
        let stale_destination = ProjectId::from("removed-team");
        {
            let mut catalog = host.catalog_state();
            catalog.list.repos.push(Listed {
                id: repository.clone(),
                name: "display-name".into(),
                path: dir.path().join("checkout"),
                hidden: false,
                forge: None,
                kind: None,
                local: None,
            });
            catalog.list.projects.extend([
                ListedProject {
                    id: owner.clone(),
                    name: "Source team".into(),
                    repos: vec![repository.clone()],
                    hidden: false,
                },
                ListedProject {
                    id: stale_destination.clone(),
                    name: "Same name".into(),
                    repos: Vec::new(),
                    hidden: true,
                },
                ListedProject {
                    id: "different-team".into(),
                    name: "Same name".into(),
                    repos: Vec::new(),
                    hidden: false,
                },
            ]);
        }
        let original = host.catalog_state().list.clone();
        let scope = RepoOperation {
            repository,
            owner,
            request: uuid::Uuid::new_v4(),
        };
        let (out, mut rx) = out_channel(&host);
        handle_workspace_event(
            &host,
            WorkspaceEvent::MoveRepo {
                repo: "display-name".into(),
                project: stale_destination,
                scope: Some(scope.clone()),
            },
            &out,
            None,
        );
        let result = recv_out(&host, &mut rx);
        assert!(
            matches!(result, HostOut::Update(HostUpdate::RepositoryFinished {
            scope: finished, error: Some(_),
        }) if finished == scope)
        );
        let stale = RepoOperation {
            owner: "different-team".into(),
            ..scope.clone()
        };
        handle_workspace_event(
            &host,
            WorkspaceEvent::UpdateRepo {
                repo: "display-name".into(),
                scope: Some(stale.clone()),
            },
            &out,
            None,
        );
        assert!(
            matches!(rx.try_recv().unwrap().0, HostOut::Update(HostUpdate::RepositoryFinished {
            scope: finished, error: Some(_),
        }) if finished == stale)
        );
        assert!(host.catalog_state().updating.is_empty());
        assert_eq!(host.catalog_state().list, original);

        // A valid destination stays unchanged when the durable write fails.
        std::fs::create_dir(dir.path().join("projects.json")).unwrap();
        assert!(
            block_on(
                &host,
                host.move_repo_with_scope(
                    "display-name",
                    &"different-team".into(),
                    Some(&scope),
                )
            )
            .is_err()
        );
        assert_eq!(host.catalog_state().list, original);
    }

    #[test]
    fn client_models_page_host_rejects_missing_catalog_identity() {
        let (_dir, host) = test_host();
        let prior = host.models().settings;
        let (out, mut rx) = out_channel(&host);
        let (commit, resolution) = commit_oneshot();
        handle_workspace_event(
            &host,
            WorkspaceEvent::SetDefaultModel {
                agent: "coder".into(),
                choice: heiko_ui_state::models::ModelChoice::new(
                    "retired-model",
                    heiko_ui_state::models::Effort::Medium,
                ),
                catalog_provider: Some("disconnected-provider".into()),
                class_a: None,
            },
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

    #[test]
    fn client_project_picker_atomic_create_rolls_back_on_real_save_failure() {
        let (dir, host) = test_host();
        let path = dir.path().join("projects.json");
        std::fs::create_dir(&path).unwrap();

        let original = host.catalog_state().list.clone();
        let request = uuid::Uuid::new_v4();
        let rejection = block_on(
            &host,
            host.create_project_for_request("  Work notes  ", Some(request)),
        );
        assert!(rejection.is_err());
        assert_eq!(host.catalog_state().list, original);
        std::fs::remove_dir(&path).unwrap();

        let id = block_on(
            &host,
            host.create_project_for_request("  Work notes  ", Some(request)),
        )
        .unwrap();
        let persisted: crate::host::config::ProjectList =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted, host.catalog_state().list);
        assert_eq!(persisted.project(&id).unwrap().name, "Work notes");
        assert_eq!(persisted.projects.len(), original.projects.len() + 1);

        // A retransmission after persistence uses only the on-disk identity.
        host.catalog_state().list = persisted.clone();
        let repeated = block_on(
            &host,
            host.create_project_for_request("Updated title", Some(request)),
        )
        .unwrap();
        assert_eq!(repeated, id);
        assert_eq!(host.catalog_state().list, persisted);
    }

    #[test]
    fn client_project_picker_rejected_phone_delivery_is_terminal() {
        let (dir, host) = test_host();
        std::fs::create_dir(dir.path().join("projects.json")).unwrap();
        let (out, mut rx) = out_channel(&host);
        let (commit, recorded) = commit_oneshot();
        let request = uuid::Uuid::new_v4().to_string();
        let original = host.catalog_state().list.clone();

        handle_workspace_event(
            &host,
            WorkspaceEvent::CreateProject {
                name: "Original rejected draft".into(),
                request: Some(request.clone()),
            },
            &out,
            Some(commit),
        );
        let (durable, result) = block_on(&host, async {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                (recorded.await.unwrap(), rx.recv().await.unwrap().0)
            })
            .await
            .unwrap()
        });
        assert!(
            durable,
            "a corrected draft cannot leave the old delivery queued"
        );
        assert!(
            matches!(result, HostOut::Update(HostUpdate::ProjectCreationFinished {
            request: reported, project: None,
        }) if reported == request)
        );
        assert_eq!(host.catalog_state().list, original);
    }

    #[test]
    fn steering_rejection_carries_only_the_failed_run_and_request() {
        let (_dir, host) = test_host();
        let (out, mut rx) = out_channel(&host);
        let run = RunId("missing-run".into());
        let event = WorkspaceEvent::Say {
            run: run.clone(),
            text: "same text".into(),
            request: Some("message-1".into()),
            model: ModelChoice::default(),
            images: Vec::new(),
            class_a: None,
        };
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
                if rejected == &run && request == "message-1" && !error.is_empty()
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
        let (_dir, host) = test_host();
        let (out, mut rx) = out_channel(&host);
        handle_workspace_event(
            &host,
            WorkspaceEvent::PluginAct {
                plugin: "missing-issues-plugin".into(),
                action: json!({"action": "edit", "issue": "is-1", "title": "Edited"}),
                asker: None,
                setup_scope: None,
                request: Some("edit-request".into()),
            },
            &out,
            None,
        );
        assert!(matches!(
            recv_out(&host, &mut rx),
            HostOut::Update(HostUpdate::PluginActionFinished {
                plugin, request, error: Some(error),
            }) if plugin == "missing-issues-plugin" && request == "edit-request" && error.contains("No plugin")
        ));
        let luau_reply = json!({"error": ["actions.edit", "cannot save"]});
        assert_eq!(
            HostUpdate::plugin_action_error(&luau_reply).as_deref(),
            Some("cannot save")
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn fork_failure_echoes_its_request_without_alerting_other_runs() {
        let (_dir, host) = test_host();
        let (out, mut rx) = out_channel(&host);
        let request = "fork-from-missing-run";
        let event = WorkspaceEvent::Fork {
            run: RunId("missing".into()),
            turn: Some(2),
            request: Some(request.into()),
            prompt: "preserve this".into(),
            model: ModelChoice::default(),
            images: Vec::new(),
        };
        let jobs = || host.jobs.load(std::sync::atomic::Ordering::SeqCst);
        let before = jobs();
        handle_workspace_event(&host, event.clone(), &out, None);
        handle_workspace_event(&host, event.clone(), &out, None);
        assert_eq!(jobs(), before + 1, "one host job for the request");
        assert!(matches!(
            recv_out(&host, &mut rx),
            HostOut::Update(HostUpdate::LaunchFailed { request: id, error })
                if id == request && !error.is_empty()
        ));
        let before = jobs();
        handle_workspace_event(&host, event, &out, None);
        assert_eq!(jobs(), before, "a rejected request is already answered");
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn project_workspace_rejections_are_scoped_and_mirrored() {
        use heiko_ui_state::project_workspace::WorkspaceOperation;

        let (_dir, host) = test_host();
        let (out, mut rx) = out_channel(&host);
        let project = heiko_ui_plugin::ProjectId("missing-project".into());
        for (operation, event, expected_request) in [
            (
                WorkspaceOperation::Move,
                WorkspaceEvent::MoveWorkspaceToRun {
                    project: project.clone(),
                    target_run: RunId("missing".into()),
                    title: "Move edits".into(),
                    request: Some("move-request".into()),
                },
                "move-request",
            ),
            (
                WorkspaceOperation::Extract,
                WorkspaceEvent::StartRunFromWorkspace {
                    project: project.clone(),
                    title: "Extract edits".into(),
                    model: ModelChoice::default(),
                    request: Some("extract-request".into()),
                },
                "extract-request",
            ),
        ] {
            handle_workspace_event(&host, event, &out, None);
            let HostOut::Update(update) = recv_out(&host, &mut rx) else {
                panic!("missing host update");
            };
            let expected = HostUpdate::ProjectWorkspaceRejected {
                project: project.clone(),
                operation,
                request: expected_request.into(),
                error: "This project has no repositories".into(),
            };
            assert_eq!(update, expected);
            let wire = crate::mirror::to_phones(&update).expect("phone feed");
            assert_eq!(
                heiko_crdt::canonical::decode::<HostUpdate>(&wire).unwrap(),
                expected
            );
        }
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
            project_list: data_dir.join("projects.json"),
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
}
