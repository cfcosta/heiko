//! Pure-Tokio [`Host`] event loop (`WorkspaceEvent` in, [`HostOut`] out) with
//! zero GPUI dependency (ADR 0028).
//!
//! Both the desktop GPUI [`Workspace`] ([`Host::attach`]) and headless
//! `heiko serve` drive the exact same [`Host::drive`] engine.

use std::sync::{Arc, Mutex};

use heiko_agent::{
    agent::Prompt,
    event::{RunEvent, StopReason},
    tool::RunId,
};
use tokio::sync::{mpsc, oneshot};

use super::*;

/// What a running [`Host`] emits to its attached frontend (desktop GPUI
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
    tx: mpsc::UnboundedSender<(WorkspaceEvent, Option<Job>)>,
    host: std::sync::Weak<Host>,
}

impl HostEventsTx {
    /// Enqueues `event` for the host event loop.
    pub fn send(&self, event: WorkspaceEvent) {
        let guard = self.host.upgrade().map(|h| h.job());
        let _ = self.tx.send((event, guard));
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
/// runtime as well, emitting [`HostOut`]s over `out` without touching GPUI.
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
        // The hidden projects every interface was last told of: the
        // ones they had as they attached, at first.
        let mut hidden = host_weak
            .upgrade()
            .map(|host| host.crdt_state().hidden_projects);
        // The runs landings go on that every interface was given.
        let mut mains: HashSet<RunId> = HashSet::new();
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
                let delta = heiko_ui_remote::class_a::ClassAState {
                    hidden_projects: now.unwrap_or_default(),
                    ..Default::default()
                };
                send_update(&out, HostUpdate::ClassADelta(Box::new(delta)));
            }
            let signing = catalog.pull_requests;
            let made: Vec<heiko_ui_remote::catalog::Repo> = catalog
                .repos
                .iter()
                .filter(|repo| {
                    repo.main.as_ref().is_some_and(|main| !mains.contains(main))
                })
                .cloned()
                .collect();
            if out
                .send(HostOut::Update(HostUpdate::catalog(catalog)))
                .is_err()
            {
                return;
            }
            // A run a repository's landings go on is made the first time
            // one is asked for (ADR 0076): every interface gets it then,
            // as history gave it the ones made before, to show its queue
            // and its cards.
            if let Some(host) = host_weak.upgrade() {
                for repo in made {
                    match host.main_view(&repo).await {
                        Ok(Some(view)) => {
                            mains.insert(view.id.clone());
                            send_update(&out, HostUpdate::History(vec![view]));
                        }
                        Ok(None) => {}
                        Err(error) => eprintln!(
                            "heiko-ui: cannot read {}'s run for landings: \
                             {error:#}",
                            repo.name
                        ),
                    }
                }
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

/// Goes on with `run`, a finished chat, on `prompt`: it shows first,
/// so it comes before what the run does, and is taken back if the run
/// cannot go on.
fn go_on(
    host: &Arc<Host>,
    run: &RunId,
    prompt: &Prompt,
    model: &ModelChoice,
    out: &OutTx,
) {
    send_update(
        out,
        HostUpdate::Resumed {
            run: run.clone(),
            prompt: prompt.text.clone(),
            model: model.clone(),
            pictures: prompt.images.iter().map(Picture::of).collect(),
        },
    );
    let (job_run, job_prompt, job_model) =
        (run.clone(), prompt.clone(), model.clone());
    let (run, failed_run) = (run.clone(), run.clone());
    let finisher = host.clone();
    spawn_host_job(
        host,
        out,
        async move |host| {
            host.resume(&job_run, job_prompt, &job_model).await?;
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
            finisher.clear_follow_ups(&failed_run);
            send_update(out, HostUpdate::ResumeFailed(failed_run));
            send_alert(out, "Could not go on with the run", error);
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

/// Emits what a drain of a main chat's queue did (ADR 0024).
pub(super) fn show_drain(host: &Arc<Host>, report: DrainReport, out: &OutTx) {
    let DrainReport {
        main,
        repo,
        elsewhere,
        landed,
        failed,
        resolve,
        notify,
        queue,
        conflicts,
    } = report;
    let has_landed = !landed.is_empty();
    // A chat allowed into this repository from another landed here
    // only: its own card says so, and it ends once it landed in each.
    let came = host.slot(&repo).map(|slot| slot.id);
    let shown = |run: RunId, landing: Result<Landing, String>| {
        match came.clone().filter(|_| elsewhere.contains(&run)) {
            Some(repo) => HostUpdate::LandedIn { run, repo, landing },
            None => HostUpdate::Landed { run, landing },
        }
    };
    for (run, landing) in landed {
        send_update(out, shown(run, Ok(landing)));
    }
    for (run, error) in failed {
        send_update(out, shown(run, Err(error)));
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
                        None => HostUpdate::Steered { run, text },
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
                Delivery::ToMain { .. } => {}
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
                    let view = host.main_view(&repo).await?;
                    host.catalog_changed();
                    Ok(view)
                },
                move |view, out| {
                    if let Some(view) = view {
                        send_update(out, HostUpdate::Run(Box::new(view)));
                    }
                    done.send(Ok(()));
                },
                move |error, _| failed.send(Err(anyhow::anyhow!(error))),
            );
        }
        conversations::Ask::Turn { turn, done } => {
            let done = Answer::new(done);
            let failed = done.clone();
            let starter = host.clone();
            let repo = turn.repo.clone();
            spawn_host_job(
                host,
                out,
                async move |host| host.main_of(&repo).await,
                move |main, out| {
                    send_update(
                        out,
                        match turn.by {
                            heiko_ui_plugin::By::Heiko => {
                                HostUpdate::HeikoTurn {
                                    run: main.clone(),
                                    prompt: turn.text.clone(),
                                }
                            }
                            heiko_ui_plugin::By::Person => {
                                HostUpdate::Event(RunEvent::Steered {
                                    run: main.clone(),
                                    text: turn.text.clone(),
                                })
                            }
                        },
                    );
                    start_turn(&starter, main, turn, done, out);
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
            for event in titler.take_unshown(&run) {
                let _ = out.send(HostOut::Streamed(event));
            }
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

/// Starts `turn` on `main`, then answers.
fn start_turn(
    host: &Arc<Host>,
    main: RunId,
    turn: heiko_ui_plugin::Turn,
    done: Answer,
    out: &OutTx,
) {
    let failed = done.clone();
    let (failed_run, by) = (main.clone(), turn.by);
    let effort = Effort::parse(&turn.effort).unwrap_or(Effort::Auto);
    let choice = ModelChoice::new(turn.model.clone(), effort);
    spawn_host_job(
        host,
        out,
        async move |host| match turn.by {
            heiko_ui_plugin::By::Heiko => {
                host.resume_by_heiko(&main, &turn.text, &choice).await
            }
            heiko_ui_plugin::By::Person => {
                host.resume(&main, &turn.text, &choice).await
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
/// closed runs (`projects.json`) or interface state (`ui.json`).
fn save_crdt_bg(host: &Arc<Host>, save_list: bool, save_ui: bool) {
    let counted = host.job();
    host.spawn(async move |host| {
        let _counted = counted;
        if let Err(error) = host.save_crdt().await {
            eprintln!("heiko-ui: cannot save CRDT state: {error:#}");
        }
        if save_list && let Err(error) = host.save_list().await {
            eprintln!("heiko-ui: cannot save closed runs: {error:#}");
        }
        if save_ui && let Err(error) = host.save_ui().await {
            eprintln!("heiko-ui: cannot save the interface's state: {error:#}");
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
    out: &OutTx,
) {
    {
        let mut updating = host.updating.lock().expect("not poisoned");
        if updating.iter().any(|repo| repo == name) {
            return;
        }
        updating.push(name.to_owned());
    }
    host.catalog_changed();
    let counted = host.job();
    let job = {
        let name = name.to_owned();
        host.spawn(async move |updater| {
            let result = updater.update_repo(&name).await;
            updater
                .updating
                .lock()
                .expect("not poisoned")
                .retain(|repo| *repo != name);
            let summary = match &result {
                Ok(updated) if updated.changed() => format!(
                    "{name} updated to {}",
                    updated.after.get(..7).unwrap_or(&updated.after)
                ),
                Ok(_) => format!("{name} is up to date"),
                Err(_) => format!("{name} was not updated"),
            };
            *updater.last_update.lock().expect("not poisoned") = Some(summary);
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
        if let (true, Err(error)) = (asked, result) {
            send_alert(
                &out,
                format!("Could not update {name}"),
                format!("{error:#}"),
            );
        }
    });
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
        for slot in slots.iter().filter(|slot| slot.local.is_none()) {
            update_in_background(&host_ref, &slot.name, false, &out);
        }
    });
}

/// Starts a run with `start` on the host, then shows it and has its
/// title written; a failure is an alert titled `failed`.
fn start_on_host<F>(
    host: &Arc<Host>,
    prompt: &str,
    start: impl FnOnce(Arc<Host>) -> F + Send + 'static,
    failed: &'static str,
    out: &OutTx,
) where
    F: Future<Output = anyhow::Result<RunView>> + Send + 'static,
{
    let (titler, prompt) = (host.clone(), prompt.to_owned());
    spawn_host_job(
        host,
        out,
        start,
        move |view, out| {
            let run = view.id.clone();
            send_update(out, HostUpdate::Run(Box::new(view)));
            for event in titler.take_unshown(&run) {
                let _ = out.send(HostOut::Streamed(event));
            }
            title_in_background(&titler, &run, &prompt, out);
        },
        alert_handler(failed),
    );
}

/// Dispatches one incoming [`WorkspaceEvent`] on `host`, emitting resulting
/// [`HostOut`] updates to `out`.
fn handle_workspace_event(
    handler: &Arc<Host>,
    event: WorkspaceEvent,
    out: &OutTx,
) {
    let incoming = event.class_a_stamp();
    match &event {
        WorkspaceEvent::UpdateRepo { repo } => {
            update_in_background(handler, repo, true, out);
        }
        WorkspaceEvent::RefreshRepos => list_forge_repos(handler, out),
        WorkspaceEvent::CloneRepos { repos, into } => {
            for name in repos {
                clone_into_heiko(handler, name, into, out);
            }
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
        } => {
            let job_prompt = Prompt::new(prompt).images(images.clone());
            let (model, project) = (model.clone(), project.clone());
            let issue = issue.clone();
            start_on_host(
                handler,
                prompt,
                async move |host| {
                    host.start_in_project(job_prompt, &model, &project, issue)
                        .await
                },
                "Could not start the run",
                out,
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
                return;
            };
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
                            watch_checks(host, run, out).await;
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
            let (job_run, done_run) = (run.clone(), run.clone());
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
                alert_handler("Could not merge the pull requests"),
            );
        }
        WorkspaceEvent::Push { repo, fetch } => {
            let (job_repo, fetch) = (repo.clone(), *fetch);
            let job = handler.spawn(async move |host| {
                let result = host.push_main(&job_repo, fetch).await;
                host.catalog_changed();
                result
            });
            let (repo, out) = (repo.clone(), out.clone());
            handler.runtime.spawn(async move {
                let result = job.await.unwrap_or_else(|error| {
                    Err(crate::push::PushFailure::Failed(error.to_string()))
                });
                send_update(&out, HostUpdate::Pushed { repo, result });
            });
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
        } => {
            let (job_plugin, plugin, action, asker) =
                (plugin.clone(), plugin.clone(), action.clone(), *asker);
            let failed = alert_handler(format!("{plugin} could not do that"));
            spawn_host_job(
                handler,
                out,
                async move |host| host.plugin_act(&job_plugin, action).await,
                move |reply, out| {
                    if let Some(reply) = reply {
                        send_update(
                            out,
                            HostUpdate::PluginReply {
                                plugin,
                                reply,
                                asker,
                            },
                        );
                    }
                },
                failed,
            );
        }
        WorkspaceEvent::PluginSettings {
            plugin,
            project,
            settings,
        } => {
            let (job_plugin, repo, settings) =
                (plugin.clone(), project.clone(), settings.clone());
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
                |(), _| {},
                alert_handler(format!("Could not save {plugin}'s settings")),
            );
        }
        WorkspaceEvent::PluginRecord {
            run, plugin, body, ..
        } => {
            if !heiko_ui_remote::update::computer_only(plugin)
                && let Some(subkey) =
                    heiko_ui_remote::class_a::plugin_record_key(plugin, body)
            {
                let (won, delta) = handler.apply_plugin_record_crdt(
                    run, plugin, &subkey, body, incoming,
                );
                save_crdt_bg(handler, false, false);
                send_update(out, HostUpdate::ClassADelta(Box::new(delta)));
                if !won {
                    return;
                }
            }
            let (job_run, job_plugin, job_body) =
                (run.clone(), plugin.clone(), body.clone());
            let (run, plugin, body) =
                (run.clone(), plugin.clone(), body.clone());
            let failed =
                alert_handler(format!("Could not save what {plugin} changed"));
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    host.store_plugin_record(&job_run, &job_plugin, &job_body)
                        .await
                },
                move |(), out| {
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
                save_crdt_bg(handler, true, false);
                send_update(out, HostUpdate::ClassADelta(Box::new(delta)));
            }
        }
        WorkspaceEvent::Say {
            run,
            text,
            model,
            images,
            ..
        } => {
            if (!handler.is_main(run) || incoming.is_some())
                && let Ok((_, delta)) =
                    handler.mark_closed_crdt(run, false, incoming)
            {
                save_crdt_bg(handler, true, false);
                send_update(out, HostUpdate::ClassADelta(Box::new(delta)));
            }
            let said = Prompt::new(text).images(images.clone());
            if !handler.begin_or_queue_say(run, said.clone(), model.clone()) {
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
                        send_update(out, HostUpdate::Steered { run, text });
                    }
                    Delivery::GoOn => {
                        go_on(&goer, &run, &said, &model, out);
                    }
                    Delivery::ToMain {
                        main,
                        text,
                        steered,
                    } => {
                        goer.finish_starting_say(&run);
                        send_alert(
                            out,
                            "Sent to the run that started it",
                            "The sub-agent had finished, so the run that started it got your message."
                                .to_owned(),
                        );
                        if steered {
                            send_update(
                                out,
                                HostUpdate::Steered { run: main, text },
                            );
                        } else {
                            resolve_main(&goer, &main, text, out);
                        }
                    }
                },
                move |error, out| {
                    err_host.clear_follow_ups(&err_run);
                    send_alert(out, "Could not send the message", error);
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
            prompt,
            model,
            images,
        } => {
            let job_prompt = Prompt::new(prompt).images(images.clone());
            let (run, turn, model) = (run.clone(), *turn, model.clone());
            start_on_host(
                handler,
                prompt,
                async move |host| {
                    host.fork(&run, turn, job_prompt, &model).await
                },
                "Could not fork the run",
                out,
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
        WorkspaceEvent::SetDefaultModel { .. }
        | WorkspaceEvent::HideModel { .. } => {
            let delta = handler.apply_model_crdt(&event, incoming);
            send_update(out, HostUpdate::ClassADelta(Box::new(delta)));
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    if let Err(error) = host.save_crdt().await {
                        eprintln!(
                            "heiko-ui: cannot save CRDT state: {error:#}"
                        );
                    }
                    let saved = host.save_kept_settings().await;
                    host.catalog_changed();
                    saved
                },
                |(), _| {},
                alert_handler("Could not save the model settings"),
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
                Queued(
                    Vec<(LandingTarget, anyhow::Result<DrainReport>)>,
                    Vec<RepoId>,
                ),
                Stacked(Vec<(RepoId, Landing)>),
            }
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    let non_main_parent = host
                        .parent_of(&job_run)
                        .await
                        .ok()
                        .filter(|parent| !host.is_main(parent));
                    if non_main_parent.is_some() {
                        let landed =
                            host.land_all_atomic(&job_run, &[]).await?;
                        Ok(LandOutcome::Stacked(landed))
                    } else {
                        let reports = host.queue_landing_all(&job_run).await?;
                        let untouched = host
                            .untouched_of(&job_run)
                            .await
                            .unwrap_or_default();
                        Ok(LandOutcome::Queued(reports, untouched))
                    }
                },
                move |outcome, out| match outcome {
                    LandOutcome::Queued(reports, untouched) => {
                        // A repository it has mounted and never changed has
                        // nothing to land (ADR 0076): it is landed there.
                        for repo in untouched {
                            send_update(
                                out,
                                HostUpdate::LandedIn {
                                    run: failed_run.clone(),
                                    repo,
                                    landing: Ok(Landing {
                                        changes: Vec::new(),
                                        conflicts: Vec::new(),
                                        head: String::new(),
                                    }),
                                },
                            );
                        }
                        for (target, report) in reports {
                            let error = match report {
                                Ok(report) => {
                                    show_drain(&shower, report, out);
                                    continue;
                                }
                                Err(error) => Err(format!("{error:#}")),
                            };
                            let run = failed_run.clone();
                            send_update(
                                out,
                                if target.home {
                                    HostUpdate::Landed {
                                        run,
                                        landing: error,
                                    }
                                } else {
                                    HostUpdate::LandedIn {
                                        run,
                                        repo: target.repo,
                                        landing: error,
                                    }
                                },
                            );
                        }
                    }
                    LandOutcome::Stacked(landings) => {
                        let combined = Landing {
                            head: landings
                                .first()
                                .map_or_else(String::new, |(_, l)| {
                                    l.head.clone()
                                }),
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
                    }
                },
                {
                    let failed_run = run.clone();
                    move |error, out| {
                        send_update(
                            out,
                            HostUpdate::Landed {
                                run: failed_run,
                                landing: Err(error),
                            },
                        );
                    }
                },
            );
        }
        WorkspaceEvent::LandIn {
            run,
            repo,
            confirmed,
        } => {
            let (job_run, failed_run) = (run.clone(), run.clone());
            let (job_repo, failed_repo) = (repo.clone(), repo.clone());
            let confirmed = confirmed.clone();
            let shower = handler.clone();
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    let name = host.name_of(&job_repo).ok_or_else(|| {
                        anyhow::anyhow!("No repository {}", job_repo.0)
                    })?;
                    host.queue_landing_in(&job_run, &name, Some(confirmed))
                        .await
                },
                move |report, out| show_drain(&shower, report, out),
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::LandedIn {
                            run: failed_run,
                            repo: failed_repo,
                            landing: Err(error),
                        },
                    );
                },
            );
        }
        WorkspaceEvent::Unqueue { run } => {
            let run = run.clone();
            let shower = handler.clone();
            spawn_host_job(
                handler,
                out,
                async move |host| host.unqueue_all(&run).await,
                move |reports, out| {
                    for report in reports {
                        show_drain(&shower, report, out);
                    }
                },
                alert_handler("Could not take the chat out of the queue"),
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
                    // Where it waited to land, read before it goes.
                    let targets = host.landing_targets(&job_run).await?;
                    host.drop_child(&job_run).await?;
                    let mut reports = Vec::new();
                    for target in targets {
                        reports.push(
                            host.unqueue_from(&job_run, &target.on).await?,
                        );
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
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    if let Err(error) = host.save_crdt().await {
                        eprintln!(
                            "heiko-ui: cannot save CRDT state: {error:#}"
                        );
                    }
                    let hidden = host.hide_project(&repo).await;
                    host.catalog_changed();
                    hidden
                },
                |(), _| {},
                alert_handler("Could not save the project list"),
            );
        }
        WorkspaceEvent::CreateProject { name } => {
            let name = name.clone();
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    let created = host.create_project(&name).await;
                    host.catalog_changed();
                    created
                },
                |_id, _| {},
                alert_handler("Could not create the project"),
            );
        }
        WorkspaceEvent::RenameProject { project, name } => {
            let (project, name) = (project.clone(), name.clone());
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    let renamed = host.rename_project(&project, &name).await;
                    host.catalog_changed();
                    renamed
                },
                |(), _| {},
                alert_handler("Could not rename the project"),
            );
        }
        WorkspaceEvent::RemoveRepo { repo } => {
            let repo = repo.clone();
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    let removed = host.remove_repo(&repo).await;
                    host.catalog_changed();
                    removed
                },
                |(), _| {},
                alert_handler("Could not remove the repository"),
            );
        }
        WorkspaceEvent::MoveRepo { repo, project } => {
            let (repo, project) = (repo.clone(), project.clone());
            spawn_host_job(
                handler,
                out,
                async move |host| {
                    let moved = host.move_repo(&repo, &project).await;
                    host.catalog_changed();
                    moved
                },
                |(), _| {},
                alert_handler("Could not move the repository"),
            );
        }
        WorkspaceEvent::OpenProjects(open) => {
            let open = open.clone();
            handler.spawn(async move |host| {
                if let Err(error) = host.set_open_projects(open).await {
                    eprintln!(
                        "heiko-ui: cannot save the project list: {error:#}"
                    );
                }
            });
        }
        WorkspaceEvent::Ui { event, .. } => {
            if heiko_ui_remote::update::computer_only(&event.plugin) {
                handler.apply_ui(event);
                let (counted, shown) = (handler.job(), event.clone());
                handler.spawn(async move |host| {
                    let _counted = counted;
                    if let Err(error) = host.save_ui().await {
                        eprintln!(
                            "heiko-ui: cannot save the interface's state: {error:#}"
                        );
                    }
                });
                send_update(out, HostUpdate::Ui(shown));
            } else {
                let delta = handler.apply_ui_crdt(event, incoming);
                save_crdt_bg(handler, false, true);
                send_update(out, HostUpdate::ClassADelta(Box::new(delta)));
            }
        }
        WorkspaceEvent::SyncClassA(remote) => {
            let (changed, joined) =
                handler.merge_class_a_crdt((**remote).clone());
            if changed {
                save_crdt_bg(handler, true, true);
                send_update(out, HostUpdate::ClassADelta(Box::new(joined)));
            }
        }
        WorkspaceEvent::Cancel { run } => handler.cancel(run),
        WorkspaceEvent::PluginCall { .. }
        | WorkspaceEvent::AskViews(_)
        | WorkspaceEvent::DropViews(_)
        | WorkspaceEvent::Pair(_) => {}
    }
}

impl Host {
    /// Starts the pure-Tokio host event loop without any GPUI dependency.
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

        // Load past runs and shipped PR sets from SQLite.
        {
            let history = host.spawn(async move |host| {
                let runs = host.history().await?;
                let shipped = host.restore_shipped_pull_requests().await;
                anyhow::Ok((runs, shipped))
            });
            let out = out_tx.clone();
            host.runtime.spawn(async move {
                match history.await {
                    Ok(Ok((runs, shipped))) => {
                        send_update(&out, HostUpdate::History(runs));
                        for (run, pr) in shipped {
                            send_update(
                                &out,
                                HostUpdate::PullRequest {
                                    run,
                                    pr: Box::new(pr),
                                },
                            );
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
        let slots = host.repos.lock().expect("not poisoned").clone();
        recover_in_background(&host, slots, &out_tx);

        // Incoming WorkspaceEvents (from desktop GPUI or headless mirror).
        {
            let (host_weak, out, closed) =
                (Arc::downgrade(&host), out_tx.clone(), closed.clone());
            host.runtime.spawn(async move {
                while let Some((event, _guard)) =
                    recv_until_closed(&mut ws_events_rx, &closed).await
                {
                    let Some(host) = host_weak.upgrade() else {
                        return;
                    };
                    handle_workspace_event(&host, event, &out);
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
                    if Workspace::is_streaming_delta(&event) {
                        if !host_ref.hold_unshown(&event)
                            && out.send(HostOut::Streamed(event)).is_err()
                        {
                            break;
                        }
                        continue;
                    }
                    if matches!(event, RunEvent::RunEnd { .. }) {
                        host_ref.catalog_changed();
                    }
                    if let RunEvent::TurnEnd { run, .. } = &event
                        && host_ref.keeps_pushing(run)
                    {
                        let run = run.clone();
                        let out_watch = out.clone();
                        host_ref.spawn(async move |pusher| {
                            match pusher.push_later_commits(&run).await {
                                Ok(true) => {
                                    watch_checks(pusher, run, out_watch).await;
                                }
                                Ok(false) => {}
                                Err(error) => {
                                    eprintln!(
                                        "heiko-ui: cannot push the turn: {error:#}"
                                    );
                                }
                            }
                        });
                    }
                    let stopped = match &event {
                        RunEvent::RunEnd {
                            stop: StopReason::Error(_),
                            ..
                        } => host_ref.stopped(),
                        _ => None,
                    };
                    let steered = match &event {
                        RunEvent::Steered { run, text } => host_ref
                            .steer_read(run, text)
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
                    let (is_sub_agent, is_main) = match &event {
                        RunEvent::RunEnd { run, .. } => {
                            let sub = host_ref.is_sub_agent(run);
                            let main = !sub && host_ref.is_main(run);
                            (sub, main)
                        }
                        _ => (false, false),
                    };
                    let sub_agent_ended = match &event {
                        RunEvent::RunEnd { run, .. } if is_sub_agent => {
                            let unread = host_ref.take_unread(run);
                            Some((
                                run.clone(),
                                unread
                                    .into_iter()
                                    .map(|prompt| prompt.text)
                                    .collect(),
                            ))
                        }
                        _ => None,
                    };
                    let unread = match &event {
                        RunEvent::RunEnd { .. } if is_sub_agent => None,
                        RunEvent::RunEnd { run, stop, .. } => {
                            let unread = host_ref.take_unread(run);
                            if *stop == StopReason::Cancelled {
                                host_ref.clear_follow_ups(run);
                                None
                            } else if !unread.is_empty() {
                                Some((
                                    run.clone(),
                                    joined(unread),
                                    host_ref.choice_of(run),
                                ))
                            } else {
                                host_ref.take_next_follow_up(run).map(
                                    |(prompt, model)| {
                                        (run.clone(), prompt, model)
                                    },
                                )
                            }
                        }
                        _ => None,
                    };
                    let main_ended = match &event {
                        RunEvent::RunEnd { run, stop, .. } if is_main => {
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
                        } if !is_main && !is_sub_agent => Some(run.clone()),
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
                    if let Some((run, text, model)) = unread {
                        go_on(&host_ref, &run, &text, &model, &out);
                    }
                    if let Some((child, unread)) = sub_agent_ended {
                        drain_on_host(
                            &host_ref,
                            &out,
                            async move |host| {
                                host.sub_agent_ended(&child, unread).await
                            },
                            "Could not land the sub-agent's work",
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
                            "Could not land what waits on main",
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
