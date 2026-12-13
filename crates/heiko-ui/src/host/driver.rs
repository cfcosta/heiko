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

mod client;
mod create_confirmation;
pub use create_confirmation::LocalEffectSession;
#[cfg(test)]
mod client_tests;
pub use client::{
    Admission,
    CommandAnswer,
    LocalClient,
    LocalSubmission,
    ReadAnswer,
    StatusAnswer,
};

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

/// Dispatches one incoming [`WorkspaceEvent`] on `host`, emitting resulting
/// [`HostOut`] updates to `out`.
fn handle_workspace_event(
    handler: &Arc<Host>,
    event: WorkspaceEvent,
    out: &OutTx,
    mut commit: Option<Commit>,
) {
    let incoming = event.class_a_stamp();
    match &event {
        WorkspaceEvent::UpdateRepo { repo, scope } => {
            let request = scope.clone().map(|scope| (scope, commit.take()));
            update_in_background(handler, repo, true, request, out);
        }
        WorkspaceEvent::RefreshRepos => list_forge_repos(handler, out),
        WorkspaceEvent::RefreshModels => {
            let host = handler.clone();
            let out = out.clone();
            let counted = handler.job();
            handler.runtime.spawn(async move {
                let report = host.sync_models().await;
                if !report.changed && !report.errors.is_empty() {
                    let detail = report
                        .errors
                        .into_iter()
                        .map(|(_, err)| err)
                        .collect::<Vec<_>>()
                        .join("\n");
                    send_alert(
                        &out,
                        "Could not refresh models",
                        format!("Kept your cached models.\n\n{detail}"),
                    );
                }
                drop(counted);
            });
        }
        WorkspaceEvent::AddLocalRepo {
            request,
            folder,
            project,
        } => {
            let (request, folder, project) =
                (request.clone(), folder.clone(), project.clone());
            let failed_request = request.clone();
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    let repo = host
                        .add_local_into(
                            &folder,
                            AddTo::Project(project),
                            |_| std::ops::ControlFlow::Continue(()),
                        )
                        .await?;
                    let project = host.project_entry(&repo.project).await;
                    Ok((project, repo))
                },
                move |(project, repo), out| {
                    let name = repo.name.clone();
                    send_update(
                        out,
                        HostUpdate::Repo {
                            project,
                            repo: Box::new(repo),
                        },
                    );
                    send_update(
                        out,
                        HostUpdate::Setup(SetupUpdate::LocalRepoAdded {
                            request,
                            result: Ok(name),
                        }),
                    );
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::Setup(SetupUpdate::LocalRepoAdded {
                            request: failed_request,
                            result: Err(error),
                        }),
                    );
                },
            );
        }
        WorkspaceEvent::CloneRepos {
            repos,
            into,
            request,
        } => {
            let request = *request;
            if request.is_some_and(|request| {
                !matches!(into, AddTo::Project(_))
                    || !handler.claim_request(&request.to_string())
            }) {
                return;
            }
            let commit = request.and_then(|_| commit.take());
            let (repos, into) = (repos.clone(), into.clone());
            let (host, out) = (handler.clone(), out.clone());
            handler.runtime.spawn(async move {
                let target = match &into {
                    AddTo::New(name) => {
                        match host.ensure_new_project(name).await {
                            Ok(id) => {
                                host.catalog_changed();
                                AddTo::Project(id)
                            }
                            Err(error) => {
                                send_alert(
                                    &out,
                                    "Could not create the project",
                                    format!("{error:#}"),
                                );
                                return;
                            }
                        }
                    }
                    other => other.clone(),
                };
                let existing_project = match into {
                    AddTo::Project(project) => Some(project),
                    _ => None,
                };
                let jobs = repos
                    .iter()
                    .map(|name| {
                        clone_into_heiko(
                            &host,
                            name,
                            &target,
                            existing_project.clone(),
                            request,
                            &out,
                        )
                    })
                    .collect::<Vec<_>>();
                if let Some(commit) = commit {
                    let results = futures_util::future::join_all(jobs).await;
                    if results.into_iter().all(|result| result.is_ok()) {
                        commit.confirm();
                    }
                }
            });
        }
        WorkspaceEvent::SetupFinished { repos } => {
            let repos = repos.clone();
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.setup_finished(&repos).await;
                    anyhow::Ok(())
                },
                |(), _| {},
                alert_handler("Could not finish setting up"),
            );
        }
        // The run is of the project its repository is in now: `project`
        // says where the person was, and the list says where it is.
        WorkspaceEvent::NewRun {
            prompt,
            model,
            project,
            images,
            issue,
            request,
        } => {
            if let Some(request) = request
                && !handler.claim_request(request)
            {
                return;
            }
            let job_prompt = Prompt::new(prompt).images(images.clone());
            let (model, project) = (model.clone(), project.clone());
            let issue = issue.clone();
            start_on_host(
                handler,
                prompt,
                request.clone(),
                async move |host| {
                    host.start_in_project(job_prompt, &model, &project, issue)
                        .await
                },
                launch_failed(handler, request.clone()),
                out,
                commit.take(),
            );
        }
        WorkspaceEvent::PreparePullRequest { run } => {
            let (job_run, run, failed_run) =
                (run.clone(), run.clone(), run.clone());
            spawn_host_job(
                handler,
                out,
                async move |host| host.prepare_pull_request(&job_run).await,
                move |draft, out| {
                    let pr = Box::new(draft);
                    send_update(out, HostUpdate::PullRequest { run, pr });
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::PullRequestState {
                            run: failed_run,
                            state: PrState::Failed(error.clone()),
                        },
                    );
                    send_alert(out, "Could not write the pull request", error);
                },
            );
        }
        WorkspaceEvent::CreatePullRequest {
            run,
            title,
            body,
            draft,
            keep_pushing,
            reviewers,
            sibling_edits,
        } => {
            let Some(prepared) = handler.draft(run) else {
                // Answered, so a waiting screen is released (issue #113).
                send_update(
                    out,
                    HostUpdate::ShipFailed {
                        run: run.clone(),
                        error: "No pull request is prepared for this run."
                            .to_owned(),
                    },
                );
                return;
            };
            // Every screen shows the opening at once (issue #113).
            send_update(
                out,
                HostUpdate::PullRequestState {
                    run: run.clone(),
                    state: PrState::Creating,
                },
            );
            let job = {
                let (run, title, body, reviewers, sibling_edits) = (
                    run.clone(),
                    title.clone(),
                    body.clone(),
                    reviewers.clone(),
                    sibling_edits.clone(),
                );
                let (draft, keep_pushing) = (*draft, *keep_pushing);
                handler.spawn(async move |host| {
                    host.ship_pull_requests(
                        &run,
                        &prepared,
                        &title,
                        &body,
                        draft,
                        keep_pushing,
                        &reviewers,
                        &sibling_edits,
                    )
                    .await
                })
            };
            let (host, run, out) = (handler.clone(), run.clone(), out.clone());
            handler.runtime.spawn(async move {
                let created = match job.await {
                    Ok(result) => result.map_err(|error| format!("{error:#}")),
                    Err(error) => Err(error.to_string()),
                };
                match created {
                    Ok((shipped, first_opened)) => {
                        let local_count = shipped.local_bookmarks.len();
                        send_update(
                            &out,
                            HostUpdate::PullRequest {
                                run: run.clone(),
                                pr: Box::new(shipped),
                            },
                        );
                        if first_opened.is_some() {
                            ensure_pr_watcher(&host, run, out);
                        } else if local_count > 0 {
                            send_update(
                                &out,
                                HostUpdate::PullRequestMerged {
                                    run,
                                    prs: local_count,
                                },
                            );
                        }
                    }
                    Err(error) => {
                        send_update(
                            &out,
                            HostUpdate::PullRequestState {
                                run,
                                state: PrState::Failed(error),
                            },
                        );
                    }
                }
            });
        }
        WorkspaceEvent::MergePullRequest { run } => {
            let (job_run, done_run, failed_run) =
                (run.clone(), run.clone(), run.clone());
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.merge_pull_requests(
                        &job_run,
                        heiko_ui_plugin::forge::MergeMethod::Squash,
                    )
                    .await
                },
                move |prs, out| {
                    send_update(
                        out,
                        HostUpdate::PullRequestMerged { run: done_run, prs },
                    );
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::ShipFailed {
                            run: failed_run,
                            error: error.clone(),
                        },
                    );
                    send_alert(out, "Could not merge the pull requests", error);
                },
            );
        }
        WorkspaceEvent::Query { sql } => {
            let sql = sql.clone();
            spawn_host_job(
                handler,
                out,
                async move |host| Ok(host.store.query(&sql, 200).await?),
                |table, out| {
                    send_update(out, HostUpdate::QueryResult(Ok(table)))
                },
                |error, out| {
                    send_update(out, HostUpdate::QueryResult(Err(error)))
                },
            );
        }
        WorkspaceEvent::Picture { run, picture } => {
            let (job_run, job_picture) = (run.clone(), picture.clone());
            let (picture, failed) = (picture.clone(), picture.clone());
            spawn_host_job(
                handler,
                out,
                async move |host| host.picture(&job_run, &job_picture).await,
                move |data, out| {
                    send_update(
                        out,
                        HostUpdate::Picture {
                            picture,
                            data: Some(data),
                            error: None,
                        },
                    );
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::Picture {
                            picture: failed,
                            data: None,
                            error: Some(error),
                        },
                    );
                },
            );
        }
        WorkspaceEvent::PluginFetch {
            plugin,
            key,
            action,
        } => {
            let (job_plugin, plugin, key, action) =
                (plugin.clone(), plugin.clone(), key.clone(), action.clone());
            let (failed_plugin, failed_key) = (plugin.clone(), key.clone());
            spawn_host_job(
                handler,
                out,
                async move |host| host.plugin_act(&job_plugin, action).await,
                move |reply, out| {
                    send_update(
                        out,
                        HostUpdate::PluginFetched {
                            plugin,
                            key,
                            reply: reply.unwrap_or_default(),
                        },
                    );
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::PluginFetched {
                            plugin: failed_plugin,
                            key: failed_key,
                            reply: serde_json::json!({ "error": error }),
                        },
                    );
                },
            );
        }
        WorkspaceEvent::PluginAct {
            plugin,
            action,
            asker,
            request,
            setup_scope,
        } => {
            let (job_plugin, plugin, action, asker) =
                (plugin.clone(), plugin.clone(), action.clone(), *asker);
            let setup_scope = setup_scope.clone();
            let request = request.clone();
            let failed_plugin = plugin.clone();
            let failed_request = request.clone();
            spawn_host_job(
                handler,
                out,
                async move |host| host.plugin_act(&job_plugin, action).await,
                move |reply, out| {
                    let error = reply
                        .as_ref()
                        .and_then(HostUpdate::plugin_action_error);
                    if let Some(reply) = reply {
                        send_update(
                            out,
                            HostUpdate::PluginReply {
                                plugin: plugin.clone(),
                                reply,
                                asker,
                                setup_scope,
                            },
                        );
                    }
                    if let Some(request) = request {
                        send_update(
                            out,
                            HostUpdate::PluginActionFinished {
                                plugin,
                                request,
                                error,
                            },
                        );
                    }
                },
                move |error, out| {
                    if let Some(request) = failed_request {
                        send_update(
                            out,
                            HostUpdate::PluginActionFinished {
                                plugin: failed_plugin,
                                request,
                                error: Some(error),
                            },
                        );
                    } else {
                        send_alert(
                            out,
                            format!("{failed_plugin} could not do that"),
                            error,
                        );
                    }
                },
            );
        }
        WorkspaceEvent::PluginSettings {
            plugin,
            project,
            settings,
        } => {
            let (job_plugin, repo, settings) =
                (plugin.clone(), project.clone(), settings.clone());
            let commit = commit.take();
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    let saved = host
                        .save_plugin_settings(&job_plugin, repo, settings)
                        .await;
                    host.catalog_changed();
                    saved
                },
                move |(), _| {
                    if let Some(commit) = commit {
                        commit.confirm();
                    }
                },
                alert_handler(format!("Could not save {plugin}'s settings")),
            );
        }
        WorkspaceEvent::PluginRecord {
            run, plugin, body, ..
        } => {
            let mut save_crdt = false;
            if !heiko_ui_state::update::computer_only(plugin)
                && let Some(subkey) =
                    heiko_ui_state::class_a::plugin_record_key(plugin, body)
            {
                let (won, delta) = handler.apply_plugin_record_crdt(
                    run, plugin, &subkey, body, incoming,
                );
                send_update(out, HostUpdate::ClassADelta(Box::new(delta)));
                if !won {
                    save_crdt_bg(handler, false, false, commit.take());
                    return;
                }
                save_crdt = true;
            }
            let (job_run, job_plugin, job_body) =
                (run.clone(), plugin.clone(), body.clone());
            let (run, plugin, body) =
                (run.clone(), plugin.clone(), body.clone());
            let failed =
                alert_handler(format!("Could not save what {plugin} changed"));
            let commit = commit.take();
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    if save_crdt {
                        host.save_crdt().await?;
                    }
                    host.store_plugin_record(&job_run, &job_plugin, &job_body)
                        .await
                },
                move |(), out| {
                    if let Some(commit) = commit {
                        commit.confirm();
                    }
                    send_update(
                        out,
                        HostUpdate::PluginRecord { run, plugin, body },
                    );
                },
                failed,
            );
        }
        WorkspaceEvent::CloseRun { run, .. } => {
            if let Ok((_, delta)) =
                handler.mark_closed_crdt(run, true, incoming)
            {
                save_crdt_bg(handler, true, false, commit.take());
                send_update(out, HostUpdate::ClassADelta(Box::new(delta)));
            } else if let Some(commit) = commit.take() {
                commit.reject();
            }
        }
        WorkspaceEvent::Say {
            run,
            text,
            request,
            model,
            images,
            ..
        } => {
            if let Some(request) = request
                && !handler.claim_request(request)
            {
                return;
            }
            if let Ok((_, delta)) =
                handler.mark_closed_crdt(run, false, incoming)
            {
                save_crdt_bg(handler, true, false, commit.take());
                send_update(out, HostUpdate::ClassADelta(Box::new(delta)));
            }
            let mut said = Prompt::new(text).images(images.clone());
            said.request.clone_from(request);
            let failed_request = request.clone();
            if !handler.begin_or_queue_say(run, said.clone(), model.clone()) {
                if let Some(commit) = commit.take() {
                    commit.confirm();
                }
                return;
            }
            let (job_run, job_said) = (run.clone(), said.clone());
            let (run, text, model) = (run.clone(), text.clone(), model.clone());
            let goer = handler.clone();
            let err_host = handler.clone();
            let err_run = run.clone();
            spawn_host_job(
                handler,
                out,
                async move |host| host.steer(&job_run, job_said).await,
                move |delivery, out| match delivery {
                    Delivery::Steered => {
                        goer.finish_starting_say(&run);
                        send_update(
                            out,
                            HostUpdate::Steered {
                                run,
                                text,
                                request: said.request,
                            },
                        );
                    }
                    Delivery::GoOn => {
                        go_on(&goer, &run, &said, &model, Vec::new(), out);
                    }
                    Delivery::ToCaller {
                        caller: main,
                        text,
                        steered,
                    } => {
                        goer.finish_starting_say(&run);
                        finish_say(out, &run, said.request.as_deref(), None);
                        send_alert(
                            out,
                            "Sent to the run that started it",
                            "The sub-agent had finished, so the run that started it got your message."
                                .to_owned(),
                        );
                        if steered {
                            send_update(
                                out,
                                HostUpdate::Steered {
                                    run: main,
                                    text,
                                    request: None,
                                },
                            );
                        } else {
                            resolve_main(&goer, &main, text, out);
                        }
                    }
                },
                move |error, out| {
                    reject_follow_ups(&err_host, &err_run, out, &error);
                    if let Some(request) = failed_request {
                        finish_say(out, &err_run, Some(&request), Some(error));
                    } else {
                        send_alert(out, "Could not send the message", error);
                    }
                },
            );
        }
        WorkspaceEvent::ResumeCutOff { run } => heiko_turn(
            handler,
            run,
            CUT_OFF.to_owned(),
            async move |host, run, _| host.resume_cut_off(&run).await,
            "Could not resume the run",
            |_| {},
            out,
        ),
        WorkspaceEvent::Fork {
            run,
            turn,
            request,
            prompt,
            model,
            images,
        } => {
            if let Some(request) = request
                && !handler.claim_request(request)
            {
                return;
            }
            let job_prompt = Prompt::new(prompt).images(images.clone());
            let (run, turn, model) = (run.clone(), *turn, model.clone());
            let failed_request = request.clone();
            start_on_host(
                handler,
                prompt,
                request.clone(),
                async move |host| {
                    host.fork(&run, turn, job_prompt, &model).await
                },
                move |error, out| {
                    if let Some(request) = failed_request {
                        send_update(
                            out,
                            HostUpdate::LaunchFailed { request, error },
                        );
                    } else {
                        send_alert(out, "Could not fork the run", error);
                    }
                },
                out,
                commit.take(),
            );
        }
        WorkspaceEvent::CompareCode { main, fork } => {
            let (job_main, job_fork) = (main.clone(), fork.clone());
            let (main, fork) = (main.clone(), fork.clone());
            let (failed_main, failed_fork) = (main.clone(), fork.clone());
            spawn_host_job(
                handler,
                out,
                async move |host| host.branch_code(&job_main, &job_fork).await,
                move |ready, out| {
                    send_update(
                        out,
                        HostUpdate::BranchCode {
                            main,
                            fork,
                            code: CodeState::Ready(ready),
                        },
                    );
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::BranchCode {
                            main: failed_main,
                            fork: failed_fork,
                            code: CodeState::Unavailable(error),
                        },
                    );
                },
            );
        }
        WorkspaceEvent::SetDefaultModel {
            choice,
            catalog_provider: Some(provider),
            ..
        } if !handler.models().admits_default(provider, &choice.model) => {
            send_alert(
                out,
                heiko_ui_state::models::SELECTION_UNAVAILABLE,
                String::new(),
            );
            // The denial is terminal. A queued phone request cannot try again
            // if the provider comes back after this selection was rejected.
            if let Some(commit) = commit.take() {
                commit.confirm();
            }
        }
        WorkspaceEvent::SetDefaultModel { .. }
        | WorkspaceEvent::HideModel { .. } => {
            let delta = handler.apply_model_crdt(&event, incoming);
            send_update(out, HostUpdate::ClassADelta(Box::new(delta)));
            let commit = commit.take();
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.save_crdt().await?;
                    let saved = host.save_kept_settings().await;
                    host.catalog_changed();
                    saved
                },
                move |(), _| {
                    if let Some(commit) = commit {
                        commit.confirm();
                    }
                },
                alert_handler(heiko_ui_state::models::SAVE_FAILED),
            );
        }
        WorkspaceEvent::PreviewLanding { run } => {
            let (job_run, run, failed_run) =
                (run.clone(), run.clone(), run.clone());
            spawn_host_job(
                handler,
                out,
                async move |host| host.preview_landing(&job_run).await,
                move |landing, out| {
                    send_update(
                        out,
                        HostUpdate::LandingPreview {
                            run,
                            preview: Ok(landing),
                        },
                    );
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::LandingPreview {
                            run: failed_run,
                            preview: Err(error),
                        },
                    );
                },
            );
        }
        WorkspaceEvent::Land { run } => {
            let (job_run, done_run, failed_run) =
                (run.clone(), run.clone(), run.clone());
            let shower = handler.clone();
            enum LandOutcome {
                Queued(Box<DrainReport>),
                Landed(Vec<(RepoId, Landing)>),
            }
            spawn_host_job(
                handler,
                out,
                // A fork lands on its parent in every repository it
                // changed at once, or waits in the parent's queue while
                // the parent runs (ADR 0076); a top-level run ships a pull
                // request instead (ADR 0077), and this refuses it.
                async move |host| {
                    if host.lands_by_queue(&job_run).await? {
                        Ok(LandOutcome::Queued(Box::new(
                            host.queue_landing(&job_run).await?,
                        )))
                    } else {
                        Ok(LandOutcome::Landed(
                            host.land_all_atomic(&job_run, &[]).await?,
                        ))
                    }
                },
                move |outcome, out| {
                    let landings = match outcome {
                        LandOutcome::Queued(report) => {
                            show_drain(&shower, *report, out);
                            return;
                        }
                        LandOutcome::Landed(landings) => landings,
                    };
                    let combined = Landing {
                        head: landings
                            .first()
                            .map_or_else(String::new, |(_, l)| l.head.clone()),
                        changes: landings
                            .into_iter()
                            .flat_map(|(_, l)| l.changes)
                            .collect(),
                        conflicts: Vec::new(),
                    };
                    send_update(
                        out,
                        HostUpdate::Landed {
                            run: done_run,
                            landing: Ok(combined),
                        },
                    );
                    shower.catalog_changed();
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::Landed {
                            run: failed_run,
                            landing: Err(error),
                        },
                    );
                },
            );
        }
        WorkspaceEvent::Unqueue { run } => {
            let run = run.clone();
            drain_on_host(
                handler,
                out,
                async move |host| host.unqueue(&run).await,
                "Could not take the chat out of the queue",
            );
        }
        WorkspaceEvent::DismissConflicts { main } => {
            let main = main.clone();
            drain_on_host(
                handler,
                out,
                async move |host| host.dismiss_conflicts(&main).await,
                "Could not save that",
            );
        }
        WorkspaceEvent::ResolveAgain { main } => {
            let (job_main, main) = (main.clone(), main.clone());
            let resolver = handler.clone();
            spawn_host_job(
                handler,
                out,
                async move |host| host.resolve_again_prompt(&job_main).await,
                move |prompt, out| resolve_main(&resolver, &main, prompt, out),
                alert_handler("Could not resolve again"),
            );
        }
        WorkspaceEvent::DropChild { run } => {
            let (job_run, run) = (run.clone(), run.clone());
            let failed_run = run.clone();
            let shower = handler.clone();
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    // Where it waited to land, read before it goes: a
                    // top-level run waits nowhere.
                    let parent = host.parent_of(&job_run).await.ok();
                    host.drop_child(&job_run).await?;
                    let mut reports = Vec::new();
                    if let Some(parent) = parent {
                        reports
                            .push(host.unqueue_from(&job_run, &parent).await?);
                    }
                    Ok(reports)
                },
                move |reports, out| {
                    send_update(
                        out,
                        HostUpdate::Dropped {
                            run,
                            result: Ok(()),
                        },
                    );
                    for report in reports {
                        show_drain(&shower, report, out);
                    }
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::Dropped {
                            run: failed_run,
                            result: Err(error),
                        },
                    );
                },
            );
        }
        WorkspaceEvent::KeepBranch { run } => {
            let (job_run, run) = (run.clone(), run.clone());
            spawn_host_job(
                handler,
                out,
                async move |host| host.keep_branch(&job_run).await,
                move |(), out| send_update(out, HostUpdate::BranchKept(run)),
                alert_handler("Could not drop the other branches"),
            );
        }
        WorkspaceEvent::HideProject { project, .. } => {
            let delta = handler.hide_project_crdt(&project.0, incoming);
            send_update(out, HostUpdate::ClassADelta(Box::new(delta)));
            let repo = project.clone();
            let commit = commit.take();
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.save_crdt().await?;
                    let hidden = host.hide_project(&repo).await;
                    host.catalog_changed();
                    hidden
                },
                move |(), _| {
                    if let Some(commit) = commit {
                        commit.confirm();
                    }
                },
                alert_handler("Could not save the project list"),
            );
        }
        WorkspaceEvent::CreateProject { name, request } => {
            let operation = match request {
                Some(request) => {
                    let Ok(id) = uuid::Uuid::parse_str(request) else {
                        return;
                    };
                    if id.get_version_num() != 4 {
                        return;
                    }
                    Some(id)
                }
                None => None,
            };
            let name = name.clone();
            let request = request.clone();
            let tracked = request.is_some();
            let commit = commit.take();
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    match host
                        .create_project_for_request(&name, operation)
                        .await
                    {
                        Ok(project) => {
                            host.catalog_changed();
                            Ok(Some(project))
                        }
                        // Tracked forms can correct a rejected submission.
                        // Finish the phone delivery so its outbox cannot
                        // later try the old name alongside the correction.
                        Err(_) if tracked => Ok(None),
                        Err(error) => Err(error),
                    }
                },
                move |project, out| {
                    if let Some(commit) = commit {
                        commit.confirm();
                    }
                    if let Some(request) = request {
                        send_update(
                            out,
                            HostUpdate::ProjectCreationFinished {
                                request,
                                project,
                            },
                        );
                    }
                },
                alert_handler("Could not create the project"),
            );
        }
        WorkspaceEvent::RenameProject { project, name } => {
            let (project, name) = (project.clone(), name.clone());
            let commit = commit.take();
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    let renamed = host.rename_project(&project, &name).await;
                    host.catalog_changed();
                    renamed
                },
                move |(), _| {
                    if let Some(commit) = commit {
                        commit.confirm();
                    }
                },
                alert_handler("Could not rename the project"),
            );
        }
        WorkspaceEvent::RemoveRepo { repo, scope } => {
            modify_repo_in_background(
                handler,
                out,
                repo.clone(),
                None,
                scope.clone(),
                commit.take(),
            );
        }
        WorkspaceEvent::MoveRepo {
            repo,
            project,
            scope,
        } => {
            modify_repo_in_background(
                handler,
                out,
                repo.clone(),
                Some(project.clone()),
                scope.clone(),
                commit.take(),
            );
        }
        WorkspaceEvent::OpenProjects(open) => {
            let open = open.clone();
            let commit = commit.take();
            handler.spawn(async move |host| {
                let saved = host.set_open_projects(open).await;
                if let Err(error) = &saved {
                    eprintln!(
                        "heiko-ui: cannot save the project list: {error:#}"
                    );
                }
                if let Some(commit) = commit {
                    if saved.is_ok() {
                        commit.confirm();
                    } else {
                        commit.reject();
                    }
                }
            });
        }
        WorkspaceEvent::Ui { event, .. } => {
            if heiko_ui_state::update::computer_only(&event.plugin) {
                handler.apply_ui(event);
                let (counted, shown) = (handler.job(), event.clone());
                let commit = commit.take();
                handler.spawn(async move |host| {
                    let _counted = counted;
                    let saved = host.save_ui().await;
                    if let Err(error) = &saved {
                        eprintln!(
                            "heiko-ui: cannot save the interface's state: \
                             {error:#}"
                        );
                    }
                    if let Some(commit) = commit {
                        if saved.is_ok() {
                            commit.confirm();
                        } else {
                            commit.reject();
                        }
                    }
                });
                send_update(out, HostUpdate::Ui(shown));
            } else {
                let delta = handler.apply_ui_crdt(event, incoming);
                save_crdt_bg(handler, false, true, commit.take());
                send_update(out, HostUpdate::ClassADelta(Box::new(delta)));
            }
        }
        WorkspaceEvent::SyncClassA(remote) => {
            let (changed, joined) =
                handler.merge_class_a_crdt((**remote).clone());
            if changed {
                save_crdt_bg(handler, true, true, commit.take());
                send_update(out, HostUpdate::ClassADelta(Box::new(joined)));
            }
        }
        WorkspaceEvent::Cancel { run } => handler.cancel(run),
        WorkspaceEvent::SetRunWorkspaceExcluded {
            project,
            run,
            excluded,
        } => {
            handler.want_run_workspace_excluded(project, run, *excluded);
            let (project, run) = (project.clone(), run.clone());
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.apply_run_workspace_exclusion(&project, &run)
                        .await
                        .map(drop)
                },
                |(), _| {},
                alert_handler("Could not update Workspace run membership"),
            );
        }
        WorkspaceEvent::RefreshProjectWorkspace { project } => {
            let project = project.clone();
            handler.project_state(&project).reset_backoff();
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.refresh_project_megamerge(&project).await.map(drop)
                },
                |(), _| {},
                |error, _| {
                    eprintln!("heiko-ui: cannot refresh Workspace: {error}");
                },
            );
        }
        WorkspaceEvent::MoveWorkspaceToRun {
            project,
            target_run,
            title,
            request,
        } => {
            let (project, target_run, title) =
                (project.clone(), target_run.clone(), title.clone());
            let failed = workspace_rejected(
                project.clone(),
                heiko_ui_state::project_workspace::WorkspaceOperation::Move,
                request.clone(),
                "Could not move changes to the run",
            );
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.move_project_workspace_to_run(
                        &project,
                        &target_run,
                        &title,
                    )
                    .await
                    .map(drop)
                },
                |(), _| {},
                failed,
            );
        }
        WorkspaceEvent::CancelQueuedWorkspaceRoute { project } => {
            let project = project.clone();
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.cancel_queued_workspace_route(&project).await.map(drop)
                },
                |(), _| {},
                alert_handler("Could not cancel queued route"),
            );
        }
        WorkspaceEvent::StartRunFromWorkspace {
            project,
            title,
            model,
            request,
        } => {
            let request = request.clone();
            let (project, title, model) =
                (project.clone(), title.clone(), model.clone());
            let failed = workspace_rejected(
                project.clone(),
                heiko_ui_state::project_workspace::WorkspaceOperation::Extract,
                request.clone(),
                "Could not start a new run from Workspace",
            );
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.start_run_from_project_workspace(
                        &project, &title, &model,
                    )
                    .await
                },
                move |(view, _snap), out| {
                    if let Some(mut view) = view {
                        view.fork_request = request;
                        send_update(out, HostUpdate::Run(Box::new(view)));
                    }
                },
                failed,
            );
        }
        WorkspaceEvent::ForkRunFromWorkspaceDependency {
            project,
            parent_run,
            title,
            model,
            request,
        } => {
            let request = request.clone();
            let (project, parent_run, title, model) = (
                project.clone(),
                parent_run.clone(),
                title.clone(),
                model.clone(),
            );
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.fork_run_from_workspace_dependency(
                        &project,
                        &parent_run,
                        &title,
                        &model,
                    )
                    .await
                },
                move |(view, _snap), out| {
                    if let Some(mut view) = view {
                        view.fork_request = request;
                        send_update(out, HostUpdate::Run(Box::new(view)));
                    }
                },
                alert_handler("Could not fork from the sibling run"),
            );
        }
        WorkspaceEvent::DismissWorkspaceDependency { project } => {
            let project = project.clone();
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.dismiss_workspace_dependency(&project).await.map(drop)
                },
                |(), _| {},
                |_, _| {},
            );
        }
        WorkspaceEvent::DiscardWorkspaceEdits { project, expected } => {
            let (project, expected) = (project.clone(), expected.clone());
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.discard_project_workspace_edits(
                        &project,
                        expected.as_ref(),
                    )
                    .await
                    .map(drop)
                },
                |(), _| {},
                alert_handler("Could not discard Workspace changes"),
            );
        }
        WorkspaceEvent::UpdateProjectFromMain { project } => {
            let project = project.clone();
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.update_project_from_main(&project).await.map(drop)
                },
                |(), _| {},
                alert_handler("Could not update Workspace from main"),
            );
        }
        WorkspaceEvent::RebaseConflictedWorkspaceRun { project, run } => {
            let (project, job_run, resolve_run) =
                (project.clone(), run.clone(), run.clone());
            let resolver = handler.clone();
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.rebase_conflicted_workspace_run(&project, &job_run)
                        .await
                },
                move |(conflicts, _snap), out| {
                    if !conflicts.is_empty() {
                        let prompt = format!(
                            "Your branch was rebased onto the updated `main` branch and now has conflict markers in: {}. Resolve the conflicts cleanly and commit with `vcs_commit`.",
                            conflicts.join(", ")
                        );
                        resolve_main(&resolver, &resolve_run, prompt, out);
                    }
                },
                alert_handler("Could not rebase the run onto main"),
            );
        }
        WorkspaceEvent::ResolveWorkspaceConflictsWithAgent {
            project,
            model,
        } => {
            let (project, model) = (project.clone(), model.clone());
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.resolve_project_workspace_with_agent(&project, &model)
                        .await
                        .map(drop)
                },
                |(), _| {},
                alert_handler("Could not resolve Workspace conflicts"),
            );
        }
        WorkspaceEvent::ApplyManualWorkspaceResolution {
            project,
            repo,
            path,
            choice,
        } => {
            let (project, repo, path, choice) =
                (project.clone(), repo.clone(), path.clone(), *choice);
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.apply_manual_workspace_resolution(
                        &project, &repo, &path, choice,
                    )
                    .await
                    .map(drop)
                },
                |(), _| {},
                alert_handler("Could not apply manual Workspace resolution"),
            );
        }
        WorkspaceEvent::LoadProjectWorkspaceFileDiff {
            project,
            repo,
            path,
            diff_key,
        } => {
            let (job_project, job_repo, job_path) =
                (project.clone(), repo.clone(), path.clone());
            let job_diff_key = diff_key.clone();
            let (ok_project, ok_repo, ok_path) =
                (project.clone(), repo.clone(), path.clone());
            let (err_project, err_repo, err_path, err_diff_key) = (
                project.clone(),
                repo.clone(),
                path.clone(),
                diff_key.clone(),
            );
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    let (loaded_key, diff) = host
                        .load_project_workspace_file_diff(
                            &job_project,
                            &job_repo,
                            &job_path,
                        )
                        .await?;
                    anyhow::ensure!(
                        loaded_key == job_diff_key,
                        "The Workspace revision changed while this diff was loading."
                    );
                    Ok((loaded_key, diff))
                },
                move |(diff_key, diff), out| {
                    send_update(
                        out,
                        HostUpdate::ProjectWorkspaceFileDiff {
                            project: ok_project,
                            repo: ok_repo,
                            path: ok_path,
                            diff_key,
                            diff,
                            error: None,
                        },
                    );
                },
                move |error, out| {
                    eprintln!("heiko-ui: cannot load Workspace diff: {error}");
                    send_update(
                        out,
                        HostUpdate::ProjectWorkspaceFileDiff {
                            project: err_project,
                            repo: err_repo,
                            path: err_path,
                            diff_key: err_diff_key,
                            diff: None,
                            error: Some(error.to_string()),
                        },
                    );
                },
            );
        }
        WorkspaceEvent::OpenProjectTerminal { project, repo } => {
            let (project, repo) = (project.clone(), repo.clone());
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.resolve_project_terminal_dir(&project, repo.as_deref())
                        .await
                },
                |dir, out| {
                    let _ = out.send(HostOut::OpenTerminal { dir });
                },
                alert_handler("Could not open terminal in Workspace"),
            );
        }
        WorkspaceEvent::OpenProjectInEditor { project, file } => {
            let (project, file) = (project.clone(), file.clone());
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.resolve_project_editor_target(&project, file.as_ref())
                        .await
                },
                |(dir, file), out| {
                    let _ = out.send(HostOut::OpenInEditor { dir, file });
                },
                alert_handler("Could not open Workspace in editor"),
            );
        }
        WorkspaceEvent::PluginCall { .. }
        | WorkspaceEvent::AskViews(_)
        | WorkspaceEvent::DropViews(_)
        | WorkspaceEvent::Pair(_) => {}
    }
    if let Some(commit) = commit {
        commit.confirm();
    }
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
        client::recover(&host, closed.clone());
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
                    if super::attach::is_streaming_delta(&event) {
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
                            stop: StopReason::Error(_),
                            ..
                        } => host_ref.stopped(),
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
    use heiko_agent::agent::Agent;
    use heiko_testing::scripted::ScriptedModel;
    use heiko_ui_plugin::Push;
    use serde_json::json;

    use super::*;
    use crate::accounts::Credentials;

    #[allow(clippy::disallowed_methods, reason = "in-memory host for tests")]
    pub(super) fn test_host() -> (tempfile::TempDir, Arc<Host>) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        test_host_on(runtime)
    }

    pub(super) fn test_host_on(
        runtime: tokio::runtime::Runtime,
    ) -> (tempfile::TempDir, Arc<Host>) {
        let dir = tempfile::tempdir().unwrap();
        let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        let config = HostConfig {
            credentials: Credentials::new(dir.path().join("config")),
            model: Some("gpt-6-luna".into()),
            store: dir.path().join("runs.db"),
            repos: dir.path().join("repos"),
            settings: dir.path().join("models.json"),
            project_list: dir.path().join("projects.json"),
            home: Some(dir.path().join("home")),
            services: Default::default(),
        };
        let (host, _events) = Host::with_agent(
            runtime,
            Agent::new(ScriptedModel::new()).name("coder"),
            store,
            config,
        );
        (dir, Arc::new(host))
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
        let (tx, mut rx) = mpsc::unbounded_channel();
        let out = OutTx {
            tx,
            host: Arc::downgrade(&host),
        };
        let (ack, delivered) = tokio::sync::oneshot::channel();
        handle_workspace_event(
            &host,
            event.clone(),
            &out,
            Some(Commit::new(move |settled| {
                let _ = ack.send(settled);
            })),
        );
        handle_workspace_event(&host, event, &out, None);
        let (started, finished, delivered) = host.runtime.block_on(async {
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
        let (tx, mut rx) = mpsc::unbounded_channel();
        let out = OutTx {
            tx,
            host: Arc::downgrade(&host),
        };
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
        let result = host.runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
                .await
                .unwrap()
                .unwrap()
                .0
        });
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
            host.runtime
                .block_on(host.move_repo_with_scope(
                    "display-name",
                    &"different-team".into(),
                    Some(&scope),
                ))
                .is_err()
        );
        assert_eq!(host.catalog_state().list, original);
    }

    #[test]
    fn client_models_page_host_rejects_missing_catalog_identity() {
        let (_dir, host) = test_host();
        let prior = host.models().settings;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let out = OutTx {
            tx,
            host: Arc::downgrade(&host),
        };
        let (resolved, resolution) = tokio::sync::oneshot::channel();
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
            Some(Commit::new(move |ack| {
                let _ = resolved.send(ack);
            })),
        );
        assert!(host.runtime.block_on(resolution).unwrap());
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
        let rejection = host.runtime.block_on(
            host.create_project_for_request("  Work notes  ", Some(request)),
        );
        assert!(rejection.is_err());
        assert_eq!(host.catalog_state().list, original);
        std::fs::remove_dir(&path).unwrap();

        let id =
            host.runtime
                .block_on(host.create_project_for_request(
                    "  Work notes  ",
                    Some(request),
                ))
                .unwrap();
        let persisted: crate::host::config::ProjectList =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted, host.catalog_state().list);
        assert_eq!(persisted.project(&id).unwrap().name, "Work notes");
        assert_eq!(persisted.projects.len(), original.projects.len() + 1);

        // A retransmission after persistence uses only the on-disk identity.
        host.catalog_state().list = persisted.clone();
        let repeated = host
            .runtime
            .block_on(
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
        let (tx, mut rx) = mpsc::unbounded_channel();
        let out = OutTx {
            tx,
            host: Arc::downgrade(&host),
        };
        let (record, recorded) = tokio::sync::oneshot::channel();
        let request = uuid::Uuid::new_v4().to_string();
        let original = host.catalog_state().list.clone();

        handle_workspace_event(
            &host,
            WorkspaceEvent::CreateProject {
                name: "Original rejected draft".into(),
                request: Some(request.clone()),
            },
            &out,
            Some(Commit::new(move |durable| {
                let _ = record.send(durable);
            })),
        );
        let (durable, result) = host.runtime.block_on(async {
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
        let (tx, mut rx) = mpsc::unbounded_channel();
        let out = OutTx {
            tx,
            host: Arc::downgrade(&host),
        };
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
        let update = host.runtime.block_on(async {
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
        let (tx, mut rx) = mpsc::unbounded_channel();
        let out = OutTx {
            tx,
            host: Arc::downgrade(&host),
        };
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
        let received = host.runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
                .await
                .expect("plugin rejection")
        });
        assert!(matches!(
            received,
            Some((HostOut::Update(HostUpdate::PluginActionFinished {
                plugin, request, error: Some(error),
            }), _)) if plugin == "missing-issues-plugin" && request == "edit-request" && error.contains("No plugin")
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
        let (tx, mut rx) = mpsc::unbounded_channel();
        let out = OutTx {
            tx,
            host: Arc::downgrade(&host),
        };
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
        let received = host.runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
                .await
                .expect("fork failure update")
        });
        assert!(matches!(
            received,
            Some((HostOut::Update(HostUpdate::LaunchFailed { request: id, error }), _))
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
        let (tx, mut rx) = mpsc::unbounded_channel();
        let out = OutTx {
            tx,
            host: Arc::downgrade(&host),
        };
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
            let received = host.runtime.block_on(async {
                tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    rx.recv(),
                )
                .await
                .expect("workspace rejection")
            });
            let expected = HostUpdate::ProjectWorkspaceRejected {
                project: project.clone(),
                operation,
                request: expected_request.into(),
                error: "This project has no repositories".into(),
            };
            let Some((HostOut::Update(update), _)) = received else {
                panic!("missing host update");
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
    #[allow(
        clippy::disallowed_methods,
        reason = "test entry point driving an in-memory host"
    )]
    fn push_record_while_unshown_is_buffered_until_run_view_arrives() {
        let (_dir, host) = test_host();

        let run = RunId("run-unshown-push".into());
        {
            let mut rt = host.run_table();
            rt.entry(&run).unshown = Some(Vec::new());
            host.unshown_count
                .store(rt.unshown_len(), std::sync::atomic::Ordering::Release);
        }

        let (tx, mut out_rx) = mpsc::unbounded_channel();
        let out_tx = OutTx {
            tx,
            host: Arc::downgrade(&host),
        };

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
    #[allow(
        clippy::disallowed_methods,
        reason = "test entry point driving an in-memory host"
    )]
    fn phone_ui_edit_commit_fires_only_after_crdt_cbor_is_durable() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        let config = HostConfig {
            credentials: Credentials::new(dir.path().join("config")),
            model: Some("gpt-6-luna".into()),
            store: dir.path().join("runs.db"),
            repos: dir.path().join("repos"),
            settings: dir.path().join("models.json"),
            project_list: dir.path().join("projects.json"),
            home: Some(dir.path().join("home")),
            services: Default::default(),
        };
        let (host, _events) = Host::with_agent(
            runtime,
            Agent::new(ScriptedModel::new()).name("coder"),
            store,
            config,
        );
        let host = Arc::new(host);
        let (tx, _out_rx) = mpsc::unbounded_channel();
        let out_tx = OutTx {
            tx,
            host: Arc::downgrade(&host),
        };

        let phone_replica = heiko_crdt::dot::ReplicaId::random();
        let stamp = heiko_crdt::dot::Hlc::new(1_000, 0, phone_replica);
        let mut delta = heiko_ui_state::class_a::ClassAState::new();
        delta.set_ui(
            "todo",
            "filter",
            Some(json!("open")),
            phone_replica,
            stamp,
        );
        let event = WorkspaceEvent::Ui {
            event: heiko_ui_plugin::UiEvent {
                plugin: "todo".into(),
                key: "filter".into(),
                value: Some(json!("open")),
            },
            class_a: Some(heiko_ui_state::workspace::ClassAStamp::new(
                stamp,
                Some(delta),
            )),
        };

        let crdt_path = dir.path().join("crdt.cbor");
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let commit = Commit::new(move |ok| {
            // At the exact instant Commit::confirm fires, `crdt.cbor` MUST
            // already be durably written on disk with the phone's edit.
            let persisted = if ok {
                let bytes = std::fs::read(&crdt_path).ok();
                bytes.and_then(|b| {
                    heiko_crdt::canonical::decode::<
                        heiko_ui_state::class_a::PersistedClassA,
                    >(&b)
                    .ok()
                })
            } else {
                None
            };
            let _ = done_tx.send((ok, persisted));
        });

        handle_workspace_event(&host, event, &out_tx, Some(commit));

        let (ok, persisted) = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("commit callback fired");
        assert!(ok, "shared UI edit commit must confirm once persisted");
        let persisted =
            persisted.expect("crdt.cbor must already be readable on disk");
        assert_eq!(
            persisted
                .state
                .ui
                .get(&("todo".to_owned(), "filter".to_owned()))
                .cloned()
                .flatten(),
            Some(json!("open"))
        );
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "test entry point driving an in-memory host"
    )]
    fn phone_ui_edit_commit_rejects_when_crdt_save_fails_and_recovers_on_replay()
     {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        let config = HostConfig {
            credentials: Credentials::new(dir.path().join("config")),
            model: Some("gpt-6-luna".into()),
            store: dir.path().join("runs.db"),
            repos: dir.path().join("repos"),
            settings: dir.path().join("models.json"),
            project_list: data_dir.join("projects.json"),
            home: Some(dir.path().join("home")),
            services: Default::default(),
        };
        let (host, _events) = Host::with_agent(
            runtime,
            Agent::new(ScriptedModel::new()).name("coder"),
            store,
            config,
        );
        let host = Arc::new(host);
        let (tx, _out_rx) = mpsc::unbounded_channel();
        let out_tx = OutTx {
            tx,
            host: Arc::downgrade(&host),
        };

        let phone_replica = heiko_crdt::dot::ReplicaId::random();
        let stamp = heiko_crdt::dot::Hlc::new(2_000, 0, phone_replica);
        let mut delta = heiko_ui_state::class_a::ClassAState::new();
        delta.set_ui(
            "todo",
            "filter",
            Some(json!("done")),
            phone_replica,
            stamp,
        );
        let event = WorkspaceEvent::Ui {
            event: heiko_ui_plugin::UiEvent {
                plugin: "todo".into(),
                key: "filter".into(),
                value: Some(json!("done")),
            },
            class_a: Some(heiko_ui_state::workspace::ClassAStamp::new(
                stamp,
                Some(delta),
            )),
        };

        // Make the CRDT directory read-only so `save_crdt` fails.
        std::fs::set_permissions(
            &data_dir,
            std::fs::Permissions::from_mode(0o500),
        )
        .unwrap();

        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let commit = Commit::new(move |ok| {
            let _ = done_tx.send(ok);
        });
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

        let (done_tx2, done_rx2) = std::sync::mpsc::channel();
        let commit2 = Commit::new(move |ok| {
            let _ = done_tx2.send(ok);
        });
        handle_workspace_event(&host, event, &out_tx, Some(commit2));

        let ok2 = done_rx2
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("replayed commit callback fired");
        assert!(ok2, "replayed edit must confirm once disk is writable");
        let bytes = std::fs::read(data_dir.join("crdt.cbor")).unwrap();
        let persisted: heiko_ui_state::class_a::PersistedClassA =
            heiko_crdt::canonical::decode(&bytes).unwrap();
        assert_eq!(
            persisted
                .state
                .ui
                .get(&("todo".to_owned(), "filter".to_owned()))
                .cloned()
                .flatten(),
            Some(json!("done"))
        );
    }
}
