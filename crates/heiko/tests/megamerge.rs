//! Host-level concurrency, watcher, mid-turn `QueuedRoute` stress tests
//! (Layer 2) and five golden human-workflow end-to-end scenarios (Layer 4)
//! for each project's always-on megamerge workspace (ADR 0078).

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use futures_util::{FutureExt as _, StreamExt as _, future::BoxFuture};
use heiko_agent::{agent::Agent, tool::RunId};
use heiko_ai::{
    llm::{EventStream, Llm, LlmError, LlmSession},
    message::{Message, Timestamp},
    responses::request::Settings,
};
use heiko_crdt::dot::ReplicaId;
use heiko_testing::{git::git, scripted::ScriptedModel};
use heiko_ui::host::{Host, HostChannels, HostOut};
use heiko_ui_plugin::{
    ProjectId,
    vcs::{Remote, Repository},
};
use heiko_ui_state::{
    models::ModelChoice,
    project_workspace::{ProjectWorkspaceSnapshot, WorkspaceSidebarIndicator},
    update::HostUpdate,
    view::{HEIKO_MESSAGE_RECORD, Origin},
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use heiko_vcs::{Checkout, CheckoutRepo, Head, Identity, JjRepository};
use tokio::sync::Notify;

use crate::common::{
    LuauSettings as _,
    host::{WAIT, host_config},
    screen::{apply_host_output, desktop_screen, shows_text},
};

const REPO_A: &str = "repo-a";
const REPO_B: &str = "repo-b";

/// Asynchronous two-way gate allowing a test to pause an agent turn at a deterministic
/// boundary (`entered` fires when the turn reaches the gate; `release` unblocks it).
#[derive(Default)]
struct TurnGate {
    entered_flag: Mutex<bool>,
    released_flag: Mutex<bool>,
    entered: Notify,
    released: Notify,
}

impl TurnGate {
    fn mark_entered(&self) {
        *self.entered_flag.lock().unwrap() = true;
        self.entered.notify_waiters();
    }

    fn wait_entered_blocking(&self) {
        let deadline = Instant::now() + WAIT;
        while !*self.entered_flag.lock().unwrap() {
            assert!(Instant::now() < deadline, "turn never reached gate");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn release(&self) {
        *self.released_flag.lock().unwrap() = true;
        self.released.notify_waiters();
    }

    async fn wait_released(&self) {
        loop {
            let notified = self.released.notified();
            if *self.released_flag.lock().unwrap() {
                return;
            }
            notified.await;
        }
    }
}

#[derive(Clone, Default)]
struct GateRegistry(Arc<Mutex<HashMap<String, Arc<TurnGate>>>>);

impl GateRegistry {
    fn gate(&self, name: &str) -> Arc<TurnGate> {
        self.0
            .lock()
            .unwrap()
            .entry(name.to_owned())
            .or_insert_with(|| Arc::new(TurnGate::default()))
            .clone()
    }
}

/// Deterministic, concurrent-safe test LLM controlled by `«...»` prompt markers:
/// - `«noop»` -> text-only reply (0 VCS commits).
/// - `«write <repo>/<path>::<content>»` -> writes `@<repo>/<path>`, calls `vcs_commit`, replies `"Done."`.
/// - `«write2 <r1>/<p1>::<c1>;;<r2>/<p2>::<c2>»` -> writes two files across repos, calls `vcs_commit`, replies `"Done."`.
/// - `«gated <gate> <repo>/<path>::<content>»` -> blocks on `<gate>` before writing `@<repo>/<path>`, commits, replies `"Done."`.
/// - `«wip <gate_before_commit> <gate_after_commit> <repo>/<path>::<content>»` -> writes `@<repo>/<path>` immediately,
///   blocks on `<gate_before_commit>`, calls `vcs_commit`, blocks on `<gate_after_commit>`, replies `"Done."`.
/// - Integration conflict resolution prompt (`Resolve the integration conflict markers...`) ->
///   writes `<repo>/<path>` (plain workspace relative path) with `resolved_by_agent\n` and replies `"Resolved."`.
/// - `RebaseConflictedWorkspaceRun` prompt (`was rebased onto the updated`) ->
///   writes `@repo-a/hot.rs` with `rebased_and_resolved\n`, calls `vcs_commit`, replies `"Resolved rebase."`.
#[derive(Clone, Default)]
struct MarkerModel {
    inner: ScriptedModel,
    gates: GateRegistry,
    drawing: Arc<Mutex<()>>,
    fail_resolve: Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Debug, Clone)]
enum Action {
    Text(&'static str),
    Write { path: String, content: String },
    Commit(String),
    WaitThen { gate: String, next: Box<Action> },
}

fn parse_marker(text: &str) -> Option<&str> {
    let start = text.find('«')? + '«'.len_utf8();
    let end = start + text[start..].find('»')?;
    Some(&text[start..end])
}

fn parse_file_spec(spec: &str) -> (String, String, String) {
    let (repo_path, content) = spec
        .split_once("::")
        .expect("file spec must be <repo>/<path>::<content>");
    let (repo, path) = repo_path
        .split_once('/')
        .expect("repo_path must be <repo>/<path>");
    (repo.to_owned(), path.to_owned(), format!("{content}\n"))
}

fn decide_action(transcript: &[Message]) -> Action {
    let Some(at) = transcript
        .iter()
        .rposition(|m| matches!(m, Message::User(_)))
    else {
        return Action::Text("Done.");
    };
    let Message::User(user) = &transcript[at] else {
        unreachable!()
    };
    let text = user.content.text();
    let step = transcript[at..]
        .iter()
        .filter(|m| matches!(m, Message::Assistant(_)))
        .count();

    if text.starts_with(
        "Resolve the integration conflict markers in the following Workspace files:",
    ) {
        if step == 0 {
            let rel_path = text
                .lines()
                .find_map(|line| {
                    let rest = line.trim().strip_prefix("- `")?;
                    rest.strip_suffix('`')
                })
                .expect("conflict prompt lists `- `<repo>/<path>``");
            return Action::Write {
                path: rel_path.to_owned(),
                content: "resolved_by_agent\n".to_owned(),
            };
        }
        return Action::Text("Resolved.");
    }

    if text.contains("was rebased onto the updated") {
        return match step {
            0 => Action::Write {
                path: format!("@{REPO_A}/hot.rs"),
                content: "rebased_and_resolved\n".to_owned(),
            },
            1 => Action::Commit("fix: resolve rebase onto main".to_owned()),
            _ => Action::Text("Resolved rebase."),
        };
    }

    if let Some((_, files)) = text.split_once("Uncommitted: ") {
        return match step {
            0 => Action::Commit(format!(
                "feat: {}",
                files.trim().trim_end_matches('.')
            )),
            _ => Action::Text("Done."),
        };
    }

    let Some(marker) = parse_marker(&text) else {
        return Action::Text("Done.");
    };
    if marker == "noop" {
        return Action::Text("Hello.");
    }
    if let Some(rest) = marker.strip_prefix("write ") {
        let (repo, path, content) = parse_file_spec(rest);
        return match step {
            0 => Action::Write {
                path: format!("@{repo}/{path}"),
                content,
            },
            1 => Action::Commit(format!("feat: {path}")),
            _ => Action::Text("Done."),
        };
    }
    if let Some(rest) = marker.strip_prefix("write2 ") {
        let (first, second) = rest
            .split_once(";;")
            .expect("write2 needs two specs separated by ;;");
        let (r1, p1, c1) = parse_file_spec(first);
        let (r2, p2, c2) = parse_file_spec(second);
        return match step {
            0 => Action::Write {
                path: format!("@{r1}/{p1}"),
                content: c1,
            },
            1 => Action::Write {
                path: format!("@{r2}/{p2}"),
                content: c2,
            },
            2 => Action::Commit(format!("feat: {p1} and {p2}")),
            _ => Action::Text("Done."),
        };
    }
    if let Some(rest) = marker.strip_prefix("gated ") {
        let (gate, spec) =
            rest.split_once(' ').expect("gated needs <gate> <spec>");
        let (repo, path, content) = parse_file_spec(spec);
        return match step {
            0 => Action::WaitThen {
                gate: gate.to_owned(),
                next: Box::new(Action::Write {
                    path: format!("@{repo}/{path}"),
                    content,
                }),
            },
            1 => Action::Commit(format!("feat: {path}")),
            _ => Action::Text("Done."),
        };
    }
    if let Some(rest) = marker.strip_prefix("wip ") {
        let mut parts = rest.splitn(3, ' ');
        let gate_before = parts.next().expect("gate_before").to_owned();
        let gate_after = parts.next().expect("gate_after").to_owned();
        let spec = parts.next().expect("spec");
        let (repo, path, content) = parse_file_spec(spec);
        return match step {
            0 => Action::Write {
                path: format!("@{repo}/{path}"),
                content,
            },
            1 => Action::WaitThen {
                gate: gate_before,
                next: Box::new(Action::Commit(format!("feat: {path}"))),
            },
            2 => Action::WaitThen {
                gate: gate_after,
                next: Box::new(Action::Text("Done.")),
            },
            _ => Action::Text("Done."),
        };
    }
    Action::Text("Done.")
}

impl Llm for MarkerModel {
    fn open(
        &self,
        settings: Settings,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        let side = settings.tools.is_empty();
        let model = self.clone();
        let open = self.inner.open(settings);
        async move {
            let inner = open.await?;
            Ok(Box::new(MarkerSession { model, inner, side })
                as Box<dyn LlmSession>)
        }
        .boxed()
    }
}

struct MarkerSession {
    model: MarkerModel,
    inner: Box<dyn LlmSession>,
    side: bool,
}

impl LlmSession for MarkerSession {
    fn settings(&self) -> &Settings {
        self.inner.settings()
    }

    fn set_reasoning(
        &mut self,
        effort: Option<heiko_ai::responses::request::ReasoningEffort>,
    ) {
        self.inner.set_reasoning(effort);
    }

    fn respond(
        &mut self,
        transcript: &[Message],
        timestamp: Timestamp,
    ) -> EventStream {
        let is_resolve = transcript.iter().any(|m| {
            matches!(
                m,
                Message::User(u)
                    if matches!(&u.content, heiko_ai::message::UserContent::Text(t)
                        if t.contains("Resolve the integration conflict markers"))
            )
        });
        let tool_results = transcript
            .iter()
            .filter(|m| matches!(m, Message::ToolResult(_)))
            .count();
        if !self.side
            && is_resolve
            && tool_results >= 1
            && self
                .model
                .fail_resolve
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Box::pin(futures_util::stream::once(async {
                heiko_ai::event::AssistantEvent::Error {
                    reason: heiko_ai::event::ErrorReason::Error,
                    message: "injected resolve provider failure".into(),
                    usage: Default::default(),
                    class: heiko_ai::retry::Class::Fatal,
                }
            }));
        }

        let action = if self
            .settings()
            .instructions
            .as_deref()
            .is_some_and(|prompt| prompt.starts_with("The run below has ended"))
        {
            Action::WaitThen {
                gate: "memory_finish".into(),
                next: Box::new(Action::Text("Nothing worth keeping.")),
            }
        } else if self.side {
            Action::Text("Workspace update")
        } else {
            decide_action(transcript)
        };

        let (wait_gate, concrete) = match action {
            Action::WaitThen { gate, next } => (Some(gate), *next),
            other => (None, other),
        };

        let stream = {
            let _lock = self.model.drawing.lock().unwrap();
            let _ = self.model.inner.clone().turn(|turn| match concrete {
                Action::Text(text) => turn.text(text),
                Action::Write { path, content } => turn.tool_call(
                    "write",
                    serde_json::json!({
                        "path": path,
                        "content": content,
                    }),
                ),
                Action::Commit(message) => turn
                    .tool_call("codemode", crate::common::vcs_commit(&message)),
                Action::WaitThen { .. } => unreachable!(),
            });
            self.inner.respond(transcript, timestamp)
        };

        if let Some(gate_name) = wait_gate {
            let gate = self.model.gates.gate(&gate_name);
            Box::pin(
                futures_util::stream::once(async move {
                    gate.mark_entered();
                    gate.wait_released().await;
                    stream
                })
                .flatten(),
            )
        } else {
            stream
        }
    }
}

struct RepoHandle {
    upstream: PathBuf,
    checkout: Checkout,
    repository: Arc<JjRepository>,
}

struct DrivenHarness {
    _temp: tempfile::TempDir,
    data_root: PathBuf,
    store: heiko_store::Store,
    gates: GateRegistry,
    fail_resolve: Arc<std::sync::atomic::AtomicBool>,
    repos: HashMap<String, RepoHandle>,
    project: ProjectId,
    host: Arc<Host>,
    channels: HostChannels,
    ui: HeadlessWorkspace,
    started_runs: Vec<RunId>,
    opened_terminals: Vec<PathBuf>,
    opened_editors: Vec<(PathBuf, Option<PathBuf>)>,
    alerts: Vec<(String, String)>,
}

impl DrivenHarness {
    fn single_repo() -> Self {
        Self::with_repos(&[REPO_A], &[("base.txt", "base\n")])
    }

    fn two_repos() -> Self {
        Self::with_repos(&[REPO_A, REPO_B], &[("base.txt", "base\n")])
    }

    fn with_repos(names: &[&str], seed_files: &[(&str, &str)]) -> Self {
        Self::with_memory(names, seed_files, false)
    }

    fn with_memory(
        names: &[&str],
        seed_files: &[(&str, &str)],
        save: bool,
    ) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let data_root = root.join("data");
        std::fs::create_dir_all(&data_root).unwrap();

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .unwrap();
        let db_path = data_root.join("runs.db");
        let store = runtime
            .block_on(heiko_store_sqlite::open(&db_path))
            .unwrap();

        let gates = GateRegistry::default();
        let fail_resolve = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let model = MarkerModel {
            gates: gates.clone(),
            fail_resolve: fail_resolve.clone(),
            ..MarkerModel::default()
        };
        heiko::install();
        let (host, events) = Host::with_agent(
            runtime,
            Agent::new(model).name("coder"),
            store.clone(),
            host_config(&data_root),
        );
        let mut host = host.with_luau_settings(
            heiko_luau_plugins::names::MEMORY,
            serde_json::json!({ "after_each_run": save }),
        );

        let mut repos = HashMap::new();
        for &name in names {
            let upstream = root.join("upstreams").join(name);
            std::fs::create_dir_all(&upstream).unwrap();
            git(&upstream, &["init", "--quiet", "-b", "main"]);
            for &(rel, body) in seed_files {
                let p = upstream.join(rel);
                if let Some(parent) = p.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(&p, body).unwrap();
            }
            git(&upstream, &["add", "."]);
            git(&upstream, &["commit", "--quiet", "-m", "initial"]);

            let checkout_dir = root.join("checkouts").join(name);
            let checkout = CheckoutRepo::import(
                upstream.to_str().unwrap(),
                checkout_dir,
                Identity::default(),
            )
            .map(Checkout::from)
            .unwrap();
            let repository = Arc::new(JjRepository::new(
                checkout.clone(),
                Identity::default(),
            ));
            host = host.with_repository(name, repository.clone());
            repos.insert(
                name.to_owned(),
                RepoHandle {
                    upstream,
                    checkout,
                    repository,
                },
            );
        }

        let project =
            host.project_of(names[0]).expect("first repo has project");
        for &extra in &names[1..] {
            host.block_on(host.move_repo(extra, &project)).unwrap();
        }

        let (host, channels) = host.drive(events);
        let mut harness = Self {
            _temp: temp,
            data_root,
            store,
            gates,
            fail_resolve,
            repos,
            project: project.clone(),
            host,
            channels,
            ui: HeadlessWorkspace::new(ReplicaId::from_bytes([1; 16])),
            started_runs: Vec::new(),
            opened_terminals: Vec::new(),
            opened_editors: Vec::new(),
            alerts: Vec::new(),
        };
        harness.send(WorkspaceEvent::OpenProjects(vec![project.clone()]));
        harness.send(WorkspaceEvent::RefreshProjectWorkspace { project });
        harness.settle();
        harness
    }

    fn workspace_root(&self) -> PathBuf {
        self.data_root
            .join("projects")
            .join(self.project.as_str())
            .join("workspace")
    }

    fn repo_workspace(&self, repo: &str) -> PathBuf {
        self.workspace_root().join(repo)
    }

    fn send(&self, event: WorkspaceEvent) {
        self.channels.events_tx.send(event);
    }

    fn drain_channels(&mut self) {
        self.drain_channels_with(&mut |_| {});
    }

    fn drain_channels_with(&mut self, observe: &mut impl FnMut(&HostOut)) {
        while let Ok((out, _job)) = self.channels.updates_rx.try_recv() {
            observe(&out);
            match out {
                HostOut::Update(update) => {
                    if let HostUpdate::Alert { title, message } = &update {
                        self.alerts.push((title.clone(), message.clone()));
                    }
                    let _ = self.ui.apply(&update, 0);
                }
                HostOut::Streamed(event) => {
                    let _ = self.ui.apply_streamed(&event, 0);
                }
                HostOut::OpenTerminal { dir } => {
                    self.opened_terminals.push(dir);
                }
                HostOut::OpenInEditor { dir, file } => {
                    self.opened_editors.push((dir, file));
                }
                HostOut::Steer { .. }
                | HostOut::OpenUrl(_)
                | HostOut::ConflictsOnMain { .. } => {}
            }
        }
    }

    fn any_run_running(&self) -> bool {
        self.started_runs.iter().any(|r| self.host.is_running(r))
            || self
                .ui
                .synced
                .runs
                .iter()
                .any(|v| self.host.is_running(&v.id))
    }

    /// Waits for all in-flight host jobs and runs to settle and drains every
    /// emitted [`HostOut`] into `self.ui`.
    fn settle(&mut self) {
        self.settle_with(|_| {});
    }

    fn settle_with(&mut self, mut observe: impl FnMut(&HostOut)) {
        let deadline = Instant::now() + WAIT;
        loop {
            self.drain_channels_with(&mut observe);
            if !self.host.busy() && !self.any_run_running() {
                std::thread::sleep(Duration::from_millis(25));
                self.drain_channels_with(&mut observe);
                if !self.host.busy() && !self.any_run_running() {
                    return;
                }
            }
            assert!(
                Instant::now() < deadline,
                "harness did not settle within {WAIT:?}; alerts={:?}",
                self.alerts
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_until(&mut self, mut predicate: impl FnMut(&Self) -> bool) {
        let deadline = Instant::now() + WAIT;
        loop {
            self.drain_channels();
            if predicate(self) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "predicate did not hold within {WAIT:?}; alerts={:?}, snap={:?}",
                self.alerts,
                self.snapshot()
            );
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    fn snapshot(&self) -> &ProjectWorkspaceSnapshot {
        self.ui.project_workspace(&self.project).expect(
            "project workspace snapshot replicated into HeadlessWorkspace",
        )
    }

    fn start_root_run(&mut self, prompt: &str, repo: &str) -> RunId {
        let view = self
            .host
            .block_on(self.host.start(prompt, &ModelChoice::default(), repo))
            .unwrap();
        self.started_runs.push(view.id.clone());
        view.id
    }
}

impl Drop for DrivenHarness {
    fn drop(&mut self) {
        self.channels.closed.cancel();
    }
}

/// Checks whether commit `ancestor` is an ancestor of `descendant` in `repo`.
fn is_ancestor(repo: &CheckoutRepo, ancestor: &str, descendant: &str) -> bool {
    if ancestor == descendant {
        return true;
    }
    // `changes_between(descendant, ancestor)` returns commits reachable from
    // `ancestor` that are NOT reachable from `descendant` (`descendant..ancestor`).
    // Thus `ancestor` is an ancestor of `descendant` iff `descendant..ancestor` is empty!
    repo.changes_between(descendant, ancestor)
        .unwrap()
        .is_empty()
}

// ============================================================================
// Layer 2 — Concurrency, Watcher & Mid-Turn `QueuedRoute` Stress Suite
// ============================================================================

/// RunEnd goes out before the memory pass finishes. Even with no route
/// queued, its final refresh must see the run idle.
#[test]
fn layer2_run_end_refresh_waits_for_plugin_teardown() {
    let mut h =
        DrivenHarness::with_memory(&[REPO_A], &[("base.txt", "base\n")], true);
    let finish = h.gates.gate("memory_finish");
    let run = h.start_root_run("«noop» Remember this convention", REPO_A);
    finish.wait_entered_blocking();
    // The event forwarder may still be processing RunEnd. Once it has,
    // the drain must stay pending until the memory pass is released.
    h.wait_until(|h| {
        h.snapshot().runs.iter().any(|r| r.run == run && r.running)
            && h.host.block_on(async {
                h.host
                    .drain_queued_workspace_routes_for_run(&run)
                    .now_or_never()
                    .is_none()
            })
    });
    finish.release();
    h.wait_until(|h| {
        h.snapshot().runs.iter().any(|r| r.run == run && !r.running)
    });
}

#[test]
fn layer2_concurrent_commits_excludes_and_refreshes_coalesce_without_stale_wc()
{
    let mut h = DrivenHarness::single_repo();

    let run_a = h.start_root_run("«write repo-a/a1.rs::fn a1() {}»", REPO_A);
    let run_b = h.start_root_run("«write repo-a/b1.rs::fn b1() {}»", REPO_A);
    let run_c = h.start_root_run("«write repo-a/c1.rs::fn c1() {}»", REPO_A);

    // Fire rapid interleaved refreshes, exclude/include toggles, and follow-up turns
    // concurrently across threads while the first wave of turns is still running.
    let tx = h.channels.events_tx.clone();
    let project = h.project.clone();
    let (ra, rb) = (run_a.clone(), run_b.clone());
    let toggler = std::thread::spawn(move || {
        for round in 0..8 {
            tx.send(WorkspaceEvent::SetRunWorkspaceExcluded {
                project: project.clone(),
                run: ra.clone(),
                excluded: round % 2 == 0,
            });
            tx.send(WorkspaceEvent::RefreshProjectWorkspace {
                project: project.clone(),
            });
            tx.send(WorkspaceEvent::SetRunWorkspaceExcluded {
                project: project.clone(),
                run: rb.clone(),
                excluded: round % 3 == 0,
            });
        }
        // End with all runs included (`excluded = false`).
        tx.send(WorkspaceEvent::SetRunWorkspaceExcluded {
            project: project.clone(),
            run: ra,
            excluded: false,
        });
        tx.send(WorkspaceEvent::SetRunWorkspaceExcluded {
            project: project.clone(),
            run: rb,
            excluded: false,
        });
        tx.send(WorkspaceEvent::RefreshProjectWorkspace { project });
    });

    toggler.join().unwrap();
    h.settle();

    // Send a second concurrent wave of turns to all three runs simultaneously.
    for (run, file) in [(&run_a, "a2.rs"), (&run_b, "b2.rs"), (&run_c, "c2.rs")]
    {
        h.send(WorkspaceEvent::Say {
            run: run.clone(),
            text: format!("«write repo-a/{file}::pub fn ok() {{}}»"),
            model: ModelChoice::default(),
            images: Vec::new(),
            request: None,
            class_a: None,
        });
    }
    h.settle();
    h.send(WorkspaceEvent::RefreshProjectWorkspace {
        project: h.project.clone(),
    });
    h.settle();

    assert!(
        h.alerts.is_empty(),
        "zero stale-working-copy or lock errors under burst load: {:?}",
        h.alerts
    );
    let ws = h.repo_workspace(REPO_A);
    for expected in ["a1.rs", "a2.rs", "b1.rs", "b2.rs", "c1.rs", "c2.rs"] {
        assert!(
            ws.join(expected).exists(),
            "expected {expected} integrated on disk in {}",
            ws.display()
        );
    }
    let snap = h.snapshot();
    assert_eq!(snap.runs.len(), 3);
    assert!(snap.runs.iter().all(|r| !r.excluded));
    assert!(snap.conflicts.is_empty());
}

/// The race behind the flaky burst test: exclude, then include, a run
/// faster than the host applies them. Each event records its wish and
/// spawns a job; the include's job can take the project lock first and
/// apply the newest wish, and the exclude's job then ran with its own,
/// stale value and left the run excluded, its files gone from Workspace.
/// A job now applies only the newest wish still waiting, so the late one
/// changes nothing.
#[test]
fn exclusion_jobs_that_run_out_of_order_keep_the_newest_wish() {
    let mut h = DrivenHarness::single_repo();
    let run = h.start_root_run("«write repo-a/a1.rs::fn a1() {}»", REPO_A);
    h.settle();
    let project = h.project.clone();

    // The exclude's event, then the include's, in event order.
    h.host.want_run_workspace_excluded(&project, &run, true);
    h.host.want_run_workspace_excluded(&project, &run, false);
    // The include's job runs first and applies the newest wish; the
    // exclude's job runs second.
    for _ in 0..2 {
        h.host
            .block_on(h.host.apply_run_workspace_exclusion(&project, &run))
            .unwrap();
    }
    h.send(WorkspaceEvent::RefreshProjectWorkspace {
        project: project.clone(),
    });
    h.settle();

    assert!(h.alerts.is_empty(), "{:?}", h.alerts);
    assert!(h.snapshot().runs.iter().all(|r| !r.excluded));
    assert!(h.repo_workspace(REPO_A).join("a1.rs").exists());
}

#[test]
fn layer2_mid_turn_queued_route_drains_on_run_end_and_handles_collision_and_cancel()
 {
    let mut h = DrivenHarness::single_repo();

    // 1. Seed a target Root run with one initial commit, then start a gated turn.
    let target = h.start_root_run("«write repo-a/shared.rs::v0_seed»", REPO_A);
    h.settle();

    // --- Case A: Clean mid-turn queue + automatic drain on RunEnd ---
    h.send(WorkspaceEvent::Say {
        run: target.clone(),
        text: "«gated gate_clean repo-a/agent_turn.rs::from_agent»".into(),
        model: ModelChoice::default(),
        images: Vec::new(),
        request: None,
        class_a: None,
    });
    h.gates.gate("gate_clean").wait_entered_blocking();
    assert!(h.host.is_running(&target), "target run is mid-turn");

    // Edit Workspace while `target` is mid-turn and route onto `target`.
    let ws_repo = h.repo_workspace(REPO_A);
    std::fs::write(ws_repo.join("drive_by.rs"), "pub fn drive_by() {}\n")
        .unwrap();
    h.send(WorkspaceEvent::MoveWorkspaceToRun {
        project: h.project.clone(),
        target_run: target.clone(),
        title: "feat: drive-by fix".into(),
        request: None,
    });
    h.wait_until(|h| h.snapshot().queued_route.is_some());
    let queued = h.snapshot().queued_route.as_ref().unwrap();
    assert_eq!(queued.target_run, target);
    assert_eq!(queued.commit_title, "feat: drive-by fix");

    // Release the mid-turn gate: RunEnd drains `queued_route`, mints the commit on
    // `target`, clears `dirty_files`, and integrates both commits in `M`.
    h.gates.gate("gate_clean").release();
    h.settle();
    h.wait_until(|h| {
        h.snapshot().queued_route.is_none()
            && h.snapshot().dirty_files.is_empty()
            && h.snapshot()
                .combined_files
                .iter()
                .any(|f| f.path == "drive_by.rs")
    });
    assert!(ws_repo.join("agent_turn.rs").exists());
    assert!(ws_repo.join("drive_by.rs").exists());

    // Confirm `HEIKO_MESSAGE_RECORD` note was appended to `target`.
    let notes = h
        .host
        .block_on(h.store.records(&target.0, HEIKO_MESSAGE_RECORD))
        .unwrap();
    assert!(
        notes.iter().any(|n| n.contains("feat: drive-by fix")),
        "expected HEIKO_MESSAGE_RECORD note on target run, got {notes:?}"
    );

    // --- Case B: Mid-turn collision leaves target clean and keeps edits in `@` ---
    h.send(WorkspaceEvent::Say {
        run: target.clone(),
        text: "«gated gate_collide repo-a/shared.rs::agent_modified_shared»"
            .into(),
        model: ModelChoice::default(),
        images: Vec::new(),
        request: None,
        class_a: None,
    });
    h.gates.gate("gate_collide").wait_entered_blocking();

    std::fs::write(ws_repo.join("shared.rs"), "user_conflicting_shared\n")
        .unwrap();
    h.send(WorkspaceEvent::MoveWorkspaceToRun {
        project: h.project.clone(),
        target_run: target.clone(),
        title: "fix: conflicting shared edit".into(),
        request: None,
    });
    h.wait_until(|h| h.snapshot().queued_route.is_some());

    // Release agent turn: agent modifies `shared.rs` too, causing a 3-way conflict
    // when the queued route preflights at RunEnd.
    h.gates.gate("gate_collide").release();
    h.settle();
    h.wait_until(|h| {
        h.snapshot().queued_route.is_none()
            && h.snapshot().last_notice.is_some()
    });
    let snap = h.snapshot();
    assert!(
        snap.conflicts.is_empty(),
        "collision must NOT inject conflicts into M or target_run: {:?}",
        snap.conflicts
    );
    assert!(
        snap.dirty_files.iter().any(|f| f.path == "shared.rs"),
        "user edit must stay intact in megamerge@ (`dirty_files`): {:?}",
        snap.dirty_files
    );
    let on_disk = std::fs::read_to_string(ws_repo.join("shared.rs")).unwrap();
    assert!(
        on_disk.contains("user_conflicting_shared")
            && on_disk.contains("agent_modified_shared"),
        "megamerge@ rebased onto updated M preserves both sides in @ without polluting M or target_run: {on_disk:?}"
    );

    // Discard the conflicting edit so Workspace is clean for Case C.
    h.send(WorkspaceEvent::DiscardWorkspaceEdits {
        project: h.project.clone(),
        expected: None,
    });
    h.settle();
    assert!(h.snapshot().dirty_files.is_empty());

    // --- Case C: CancelQueuedWorkspaceRoute & CloseRun mid-turn preserve `@` ---
    h.send(WorkspaceEvent::Say {
        run: target.clone(),
        text: "«gated gate_cancel repo-a/later.rs::later»".into(),
        model: ModelChoice::default(),
        images: Vec::new(),
        request: None,
        class_a: None,
    });
    h.gates.gate("gate_cancel").wait_entered_blocking();

    std::fs::write(ws_repo.join("keep_me.rs"), "pub const KEEP: usize = 7;\n")
        .unwrap();
    h.send(WorkspaceEvent::MoveWorkspaceToRun {
        project: h.project.clone(),
        target_run: target.clone(),
        title: "feat: keep me".into(),
        request: None,
    });
    h.wait_until(|h| h.snapshot().queued_route.is_some());

    // User cancels the queued route explicitly before RunEnd.
    h.send(WorkspaceEvent::CancelQueuedWorkspaceRoute {
        project: h.project.clone(),
    });
    h.wait_until(|h| h.snapshot().queued_route.is_none());
    assert_eq!(
        std::fs::read_to_string(ws_repo.join("keep_me.rs")).unwrap(),
        "pub const KEEP: usize = 7;\n"
    );

    // Re-queue and then close `target` mid-turn: queued_route clears and bytes stay in `@`.
    h.send(WorkspaceEvent::MoveWorkspaceToRun {
        project: h.project.clone(),
        target_run: target.clone(),
        title: "feat: keep me across close".into(),
        request: None,
    });
    h.wait_until(|h| h.snapshot().queued_route.is_some());

    h.send(WorkspaceEvent::CloseRun {
        run: target.clone(),
        class_a: None,
    });
    h.gates.gate("gate_cancel").release();
    h.settle();
    h.send(WorkspaceEvent::RefreshProjectWorkspace {
        project: h.project.clone(),
    });
    h.settle();

    assert!(h.snapshot().queued_route.is_none());
    assert!(
        h.snapshot()
            .dirty_files
            .iter()
            .any(|f| f.path == "keep_me.rs")
    );
    assert_eq!(
        std::fs::read_to_string(ws_repo.join("keep_me.rs")).unwrap(),
        "pub const KEEP: usize = 7;\n"
    );
}

#[test]
fn layer2_external_editor_saves_and_ignored_dir_churn_wake_debounced_watcher() {
    let mut h = DrivenHarness::single_repo();
    assert!(h.snapshot().dirty_files.is_empty());

    let ws_repo = h.repo_workspace(REPO_A);
    std::fs::create_dir_all(ws_repo.join("src")).unwrap();
    std::fs::create_dir_all(ws_repo.join("target/debug")).unwrap();
    std::fs::create_dir_all(ws_repo.join("node_modules/pkg")).unwrap();

    // Write heavy ignored build/dependency artifacts AND one real source file
    // without dispatching any manual RefreshProjectWorkspace event.
    for i in 0..25 {
        std::fs::write(
            ws_repo.join(format!("target/debug/blob_{i}.o")),
            vec![b'x'; 256],
        )
        .unwrap();
        std::fs::write(
            ws_repo.join(format!("node_modules/pkg/f_{i}.js")),
            "module.exports = 1;\n",
        )
        .unwrap();
    }
    std::fs::write(
        ws_repo.join("src/watched.rs"),
        "pub fn saved_in_editor() {}\n",
    )
    .unwrap();

    // The 300ms debounced watcher wakes automatically and snapshots `src/watched.rs`.
    h.wait_until(|h| {
        h.snapshot()
            .dirty_files
            .iter()
            .any(|f| f.path == "src/watched.rs")
    });
    let rev_after_source_save = h.snapshot().revision;
    assert_eq!(
        h.snapshot().sidebar_indicator(),
        Some(WorkspaceSidebarIndicator::Dirty)
    );

    // Churning strictly inside `target/` must NOT trigger any new snapshot revision.
    std::fs::write(ws_repo.join("target/debug/extra.o"), "ignored").unwrap();
    std::thread::sleep(Duration::from_millis(650));
    h.drain_channels();
    assert_eq!(
        h.snapshot().revision,
        rev_after_source_save,
        "target/ churn must not trigger spurious jj working-copy snapshots"
    );
}

// ============================================================================
// Layer 4 — Five Golden Human-Workflow End-to-End Scenarios
// ============================================================================

#[test]
fn live_terminal_snapshot_desktop_launch_resolves_only_the_requested_repository()
 {
    let mut h = DrivenHarness::two_repos();
    assert!(h.opened_terminals.is_empty());

    h.send(WorkspaceEvent::OpenProjectTerminal {
        project: h.project.clone(),
        repo: Some(REPO_B.into()),
    });
    h.settle();

    assert_eq!(h.opened_terminals, [h.repo_workspace(REPO_B)]);
}

#[test]
fn golden_1_parallel_multi_repo_runs_converge_live_while_uncommitted_wip_stays_isolated()
 {
    let mut h = DrivenHarness::two_repos();

    // Start `run_1` with uncommitted WIP gated BEFORE `vcs_commit`.
    let run_1 = h.start_root_run(
        "«wip before_commit after_commit repo-a/auth.rs::pub fn login() {}»",
        REPO_A,
    );
    let run_2 = h.start_root_run(
        "«write repo-b/client.ts::export const api = true;»",
        REPO_B,
    );

    h.gates.gate("before_commit").wait_entered_blocking();
    h.send(WorkspaceEvent::RefreshProjectWorkspace {
        project: h.project.clone(),
    });
    h.wait_until(|h| {
        h.snapshot()
            .combined_files
            .iter()
            .any(|f| f.repo == REPO_B && f.path == "client.ts")
    });

    // Uncommitted turn WIP (`run_1@`) must NOT appear in `<workspace>/repo-a/` yet!
    assert!(
        !h.repo_workspace(REPO_A).join("auth.rs").exists(),
        "uncommitted turn WIP must never leak into project Workspace before vcs_commit"
    );

    // Release `before_commit` while holding `after_commit`: `TurnHooks::on_commit`
    // refreshes `M` immediately mid-run before `RunEnd` even fires!
    h.gates.gate("before_commit").release();
    h.gates.gate("after_commit").wait_entered_blocking();
    h.wait_until(|h| {
        h.snapshot()
            .combined_files
            .iter()
            .any(|f| f.repo == REPO_A && f.path == "auth.rs")
    });
    assert!(
        h.repo_workspace(REPO_A).join("auth.rs").exists(),
        "TurnHooks::on_commit updated Workspace live before RunEnd"
    );
    assert!(h.repo_workspace(REPO_B).join("client.ts").exists());

    h.gates.gate("after_commit").release();
    h.settle();

    // Check attribution in combined_files.
    let auth_entry = h
        .snapshot()
        .combined_files
        .iter()
        .find(|f| f.repo == REPO_A && f.path == "auth.rs")
        .unwrap();
    assert_eq!(auth_entry.touched_by, vec![run_1]);
    let client_entry = h
        .snapshot()
        .combined_files
        .iter()
        .find(|f| f.repo == REPO_B && f.path == "client.ts")
        .unwrap();
    assert_eq!(client_entry.touched_by, vec![run_2]);

    // Check 2-repo OpenProjectTerminal (`<workspace>/`) & OpenProjectInEditor (`.code-workspace`).
    h.send(WorkspaceEvent::OpenProjectTerminal {
        project: h.project.clone(),
        repo: None,
    });
    h.send(WorkspaceEvent::OpenProjectInEditor {
        project: h.project.clone(),
        file: None,
    });
    let diff_key = h.snapshot().diff_key_for(REPO_A);
    h.send(WorkspaceEvent::LoadProjectWorkspaceFileDiff {
        project: h.project.clone(),
        repo: REPO_A.into(),
        path: "auth.rs".into(),
        diff_key,
    });
    let expected_project = h.project.clone();
    let mut received_file_diff = false;
    h.settle_with(|out| {
        if let HostOut::Update(HostUpdate::ProjectWorkspaceFileDiff {
            project,
            repo,
            path,
            diff: Some(_),
            error: None,
            ..
        }) = out
            && project == &expected_project
            && repo == REPO_A
            && path == "auth.rs"
        {
            received_file_diff = true;
        }
    });

    assert_eq!(h.opened_terminals.last(), Some(&h.workspace_root()));
    let (editor_dir, code_ws_file) = h.opened_editors.last().unwrap();
    assert_eq!(editor_dir, &h.workspace_root());
    let code_ws_path =
        code_ws_file.as_ref().expect(".code-workspace generated");
    assert_eq!(
        code_ws_path.extension().and_then(|s| s.to_str()),
        Some("code-workspace")
    );
    let code_ws_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(code_ws_path).unwrap())
            .unwrap();
    let folder_paths: Vec<&str> = code_ws_json["folders"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["path"].as_str())
        .collect();
    assert_eq!(folder_paths, vec![REPO_A, REPO_B]);

    // Check on-demand `ProjectWorkspaceFileDiff` delivery from host.
    assert!(
        received_file_diff,
        "full unified FileDiff delivered on demand via HostUpdate::ProjectWorkspaceFileDiff"
    );
}

#[test]
fn golden_2_drive_by_move_to_zero_commit_and_n_commit_runs_plus_multi_repo_atomic_refusal()
 {
    let mut h = DrivenHarness::two_repos();

    // `run_zero` has 0 VCS commits; `run_n` has 1 commit in `repo-a`.
    let run_zero = h.start_root_run("«noop»", REPO_A);
    let run_n = h.start_root_run(
        "«write repo-a/owned_by_n.rs::pub fn n_api() -> i32 { 1 }»",
        REPO_A,
    );
    h.settle();

    // 1. Route drive-by edit onto 0-commit `run_zero`.
    std::fs::write(
        h.repo_workspace(REPO_A).join("zero_boot.rs"),
        "pub fn boot() {}\n",
    )
    .unwrap();
    h.send(WorkspaceEvent::MoveWorkspaceToRun {
        project: h.project.clone(),
        target_run: run_zero.clone(),
        title: "feat: bootstrap zero-commit run".into(),
        request: None,
    });
    h.settle();

    assert!(h.snapshot().dirty_files.is_empty());
    let zero_summary = h
        .snapshot()
        .runs
        .iter()
        .find(|r| r.run == run_zero)
        .unwrap();
    assert!(zero_summary.touched_repos.contains(&REPO_A.to_owned()));

    // PR branch purity: `Head::Megamerge` must NEVER be an ancestor of `run_zero`.
    {
        let repo_a = h.repos[REPO_A].checkout.blocking();
        let mm_head = repo_a
            .head(&Head::Megamerge(h.project.clone()))
            .unwrap()
            .unwrap();
        let zero_head =
            repo_a.head(&Head::Run(run_zero.clone())).unwrap().unwrap();
        assert!(
            !is_ancestor(repo_a, &mm_head, &zero_head),
            "megamerge commit must never pollute a run's PR branch ancestry"
        );
    }
    // Forking `run_zero` succeeds because `MoveWorkspaceToRun` recorded a `Link`!
    let forked_zero = h
        .host
        .block_on(h.host.fork(
            &run_zero,
            None,
            "«noop»",
            &ModelChoice::default(),
        ))
        .expect("0-commit run with routed Workspace commit is forkable");
    h.started_runs.push(forked_zero.id.clone());
    h.settle();
    h.host.block_on(h.host.drop_child(&forked_zero.id)).unwrap();
    h.settle();

    // 2. Route atomic 2-repo edit onto N-commit `run_n`.
    std::fs::write(
        h.repo_workspace(REPO_A).join("n_extra.rs"),
        "pub const EXTRA: bool = true;\n",
    )
    .unwrap();
    std::fs::write(
        h.repo_workspace(REPO_B).join("n_partner.ts"),
        "export const partner = 42;\n",
    )
    .unwrap();
    h.send(WorkspaceEvent::MoveWorkspaceToRun {
        project: h.project.clone(),
        target_run: run_n.clone(),
        title: "feat: cross-repo polish".into(),
        request: None,
    });
    h.settle();
    assert!(h.snapshot().dirty_files.is_empty());
    assert!(h.repo_workspace(REPO_A).join("n_extra.rs").exists());
    assert!(h.repo_workspace(REPO_B).join("n_partner.ts").exists());

    // 3. Multi-repo atomic refusal: modify `zero_boot.rs` (owned by `run_zero`) in `repo-a`
    // AND `clean_b.ts` in `repo-b`, then try moving to `run_n`. Neither repo may mutate!
    let repo_b_n_before = h.repos[REPO_B]
        .checkout
        .blocking()
        .head(&Head::Run(run_n.clone()))
        .unwrap();
    std::fs::write(
        h.repo_workspace(REPO_A).join("zero_boot.rs"),
        "pub fn boot_depending_on_zero() {}\n",
    )
    .unwrap();
    std::fs::write(
        h.repo_workspace(REPO_B).join("clean_b.ts"),
        "export const shouldNotPartialCommit = true;\n",
    )
    .unwrap();

    h.send(WorkspaceEvent::MoveWorkspaceToRun {
        project: h.project.clone(),
        target_run: run_n.clone(),
        title: "fix: should refuse atomically".into(),
        request: None,
    });
    h.settle();

    let repo_b_n_after = h.repos[REPO_B]
        .checkout
        .blocking()
        .head(&Head::Run(run_n))
        .unwrap();
    assert_eq!(
        repo_b_n_before, repo_b_n_after,
        "multi-repo preflight must refuse before mutating ANY repository"
    );
    assert!(
        h.snapshot().last_notice.is_some(),
        "user receives clear refusal notice"
    );
    assert_eq!(h.snapshot().dirty_files.len(), 2);
}

#[test]
fn golden_3_workspace_extracts_clean_edits_and_forks_dependent_edits() {
    let mut h = DrivenHarness::single_repo();

    let run_a = h.start_root_run(
        "«write repo-a/api.rs::pub fn v1() -> &'static str { \"a\" }»",
        REPO_A,
    );
    h.settle();

    // 1. Independent edit extracts cleanly into a brand-new Root run off `main`.
    std::fs::write(
        h.repo_workspace(REPO_A).join("standalone.rs"),
        "pub fn standalone() {}\n",
    )
    .unwrap();
    h.send(WorkspaceEvent::StartRunFromWorkspace {
        project: h.project.clone(),
        title: "feat: standalone module".into(),
        model: ModelChoice::default(),
        request: None,
    });
    h.settle();

    assert!(h.snapshot().dirty_files.is_empty());
    assert!(h.snapshot().dependency_block.is_none());
    assert_eq!(h.snapshot().runs.len(), 2);
    let extracted_run = h
        .snapshot()
        .runs
        .iter()
        .find(|r| r.run != run_a)
        .unwrap()
        .run
        .clone();
    {
        let repo = h.repos[REPO_A].checkout.blocking();
        let mm_head = repo
            .head(&Head::Megamerge(h.project.clone()))
            .unwrap()
            .unwrap();
        let new_head = repo.head(&Head::Run(extracted_run)).unwrap().unwrap();
        assert!(
            !is_ancestor(repo, &mm_head, &new_head),
            "extracted Root run sits cleanly on trunk, never descending from M"
        );
        assert!(
            repo.file_at(&new_head, "api.rs").unwrap().is_none(),
            "extracted Root run does not carry sibling run_a's files"
        );
    }

    // 2. Dependent edit overlapping `run_a`'s `api.rs` triggers `dependency_block`
    // with zero mutation, then `ForkRunFromWorkspaceDependency` creates a `Fork` off `run_a`.
    let runs_before_block =
        h.host.block_on(h.store.retained_runs()).unwrap().len();
    std::fs::write(
        h.repo_workspace(REPO_A).join("api.rs"),
        "pub fn v1() -> &'static str { \"extended_on_a\" }\n",
    )
    .unwrap();

    h.send(WorkspaceEvent::StartRunFromWorkspace {
        project: h.project.clone(),
        title: "feat: extend v1 api".into(),
        model: ModelChoice::default(),
        request: None,
    });
    h.settle();

    let runs_after_block =
        h.host.block_on(h.store.retained_runs()).unwrap().len();
    assert_eq!(
        runs_before_block, runs_after_block,
        "blocked StartRunFromWorkspace must not create orphan runs in SQLite"
    );
    let block = h
        .snapshot()
        .dependency_block
        .as_ref()
        .expect("dependency_block populated");
    assert_eq!(block.blocking_runs, vec![run_a.clone()]);
    assert_eq!(block.paths, vec!["api.rs".to_owned()]);
    assert!(!h.snapshot().dirty_files.is_empty());

    // Choose `Fork from run_a`.
    let mut screen = desktop_screen(
        heiko_ui_state::route::Route::Workspace,
        [HostUpdate::Snapshot(Box::new(h.ui.synced.clone()))],
    );
    screen.state_mut().take_workspace_events();
    let fork_btn = screen
        .elements()
        .into_iter()
        .find(|el| {
            el.role == "button"
                && el
                    .label
                    .as_deref()
                    .or(el.text.as_deref())
                    .is_some_and(|label| label.starts_with("Fork from "))
                && !el.inert
                && !el.exiting
                && el.visible[2] > 0.0
                && el.visible[3] > 0.0
        })
        .expect("click the sibling fork");
    let [x, y, w, h_btn] = fork_btn.rect;
    screen.click_xy(x + w / 2.0, y + h_btn / 2.0);
    let event = screen
        .state_mut()
        .take_workspace_events()
        .into_iter()
        .find(|event| {
            matches!(
                event,
                WorkspaceEvent::ForkRunFromWorkspaceDependency { .. }
            )
        })
        .expect("fork request");
    assert!(
        matches!(&event, WorkspaceEvent::ForkRunFromWorkspaceDependency {
        project, parent_run, title, request: Some(_), ..
    } if project == &h.project && parent_run == &run_a && title == "feat: extend v1 api")
    );
    h.send(event);
    h.settle_with(|output| apply_host_output(&mut screen, output));

    assert!(h.snapshot().dependency_block.is_none());
    assert!(h.snapshot().dirty_files.is_empty());
    // `M` still merges ONLY Root runs (2 Root runs), so before landing the fork,
    // `<workspace>/repo-a/api.rs` still reflects `run_a`'s committed head!
    assert_eq!(h.snapshot().runs.len(), 2);
    assert_eq!(
        std::fs::read_to_string(h.repo_workspace(REPO_A).join("api.rs"))
            .unwrap(),
        "pub fn v1() -> &'static str { \"a\" }\n"
    );

    // Find the new Fork run and land it onto `run_a`: `M` immediately updates to `"extended_on_a"`!
    let fork_id = h
        .ui
        .synced
        .runs
        .iter()
        .find(|v| matches!(&v.origin, Origin::Fork { from, .. } if from == &run_a))
        .expect("fork run replicated to UI")
        .id
        .clone();
    screen.settle();
    assert_eq!(
        screen.state().route,
        heiko_ui_rune::ShellRoute::Run(fork_id.0.to_string())
    );
    assert!(shows_text(&screen, "feat: extend v1 api"));
    h.send(WorkspaceEvent::Land { run: fork_id });
    h.settle();
    h.wait_until(|h| {
        std::fs::read_to_string(h.repo_workspace(REPO_A).join("api.rs"))
            .unwrap_or_default()
            .contains("extended_on_a")
    });
}

#[test]
fn golden_4_three_run_conflict_lifecycle_exclude_manual_and_resolve_with_agent()
{
    let mut h = DrivenHarness::single_repo();

    let run_a = h.start_root_run(
        "«write repo-a/shared.rs::pub const WHO: &str = \"run_a\";»",
        REPO_A,
    );
    let run_b = h.start_root_run(
        "«write repo-a/shared.rs::pub const WHO: &str = \"run_b\";»",
        REPO_A,
    );
    let run_c = h.start_root_run(
        "«write repo-a/c_only.rs::pub const C: usize = 3;»",
        REPO_A,
    );
    h.settle();

    // Both `run_a` and `run_b` succeeded without blocking; `M` surfaces the conflict.
    assert_eq!(h.snapshot().conflicts.len(), 1);
    let conflict = &h.snapshot().conflicts[0];
    assert_eq!(conflict.path, "shared.rs");
    let colliding: BTreeSet<RunId> =
        conflict.colliding_runs.iter().cloned().collect();
    assert_eq!(
        colliding,
        [run_a.clone(), run_b.clone()].into_iter().collect()
    );
    assert_eq!(
        h.snapshot().sidebar_indicator(),
        Some(WorkspaceSidebarIndicator::Conflict)
    );

    // 1. Exclude `run_b` -> conflicts vanish immediately; `run_a` and `run_c` remain integrated.
    h.send(WorkspaceEvent::SetRunWorkspaceExcluded {
        project: h.project.clone(),
        run: run_b.clone(),
        excluded: true,
    });
    h.settle();
    assert!(h.snapshot().conflicts.is_empty());
    assert_eq!(
        std::fs::read_to_string(h.repo_workspace(REPO_A).join("shared.rs"))
            .unwrap(),
        "pub const WHO: &str = \"run_a\";\n"
    );
    assert!(h.repo_workspace(REPO_A).join("c_only.rs").exists());

    // Re-include `run_b` -> conflict returns cleanly.
    h.send(WorkspaceEvent::SetRunWorkspaceExcluded {
        project: h.project.clone(),
        run: run_b.clone(),
        excluded: false,
    });
    h.settle();
    assert_eq!(h.snapshot().conflicts.len(), 1);

    // Record `run_a` and `run_b` commit hashes and `runs.db` Root count before `Resolve with agent`.
    let (head_a_before, head_b_before) = {
        let repo = h.repos[REPO_A].checkout.blocking();
        (
            repo.head(&Head::Run(run_a.clone())).unwrap(),
            repo.head(&Head::Run(run_b.clone())).unwrap(),
        )
    };
    let root_runs_before: BTreeSet<String> = h
        .host
        .block_on(h.store.retained_runs())
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();

    // 2. Resolve with agent -> runs ephemeral agent on PlainWorkspace, folds resolution into `M`,
    // adds ZERO rows to `runs.db`, and leaves `run_a` and `run_b` commits untouched!
    h.send(WorkspaceEvent::ResolveWorkspaceConflictsWithAgent {
        project: h.project.clone(),
        model: ModelChoice::default(),
    });
    h.settle();

    assert!(
        h.snapshot().conflicts.is_empty(),
        "ResolveWorkspaceConflictsWithAgent resolved M: {:?}",
        h.snapshot()
    );
    assert!(h.snapshot().dirty_files.is_empty());
    assert_eq!(
        std::fs::read_to_string(h.repo_workspace(REPO_A).join("shared.rs"))
            .unwrap(),
        "resolved_by_agent\n"
    );

    let root_runs_after: BTreeSet<String> = h
        .host
        .block_on(h.store.retained_runs())
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(
        root_runs_before, root_runs_after,
        "ephemeral conflict resolution must never add synthetic runs to runs.db"
    );
    {
        let repo = h.repos[REPO_A].checkout.blocking();
        assert_eq!(repo.head(&Head::Run(run_a)).unwrap(), head_a_before);
        assert_eq!(
            repo.head(&Head::Run(run_b.clone())).unwrap(),
            head_b_before
        );
    }

    // 3. Excluding `run_b` after resolution prunes `shared.rs`'s merge override cleanly
    // (zero phantom `resolved_by_agent` leak) while preserving `run_c`!
    h.send(WorkspaceEvent::SetRunWorkspaceExcluded {
        project: h.project.clone(),
        run: run_b,
        excluded: true,
    });
    h.settle();
    assert!(h.snapshot().conflicts.is_empty());
    assert_eq!(
        std::fs::read_to_string(h.repo_workspace(REPO_A).join("shared.rs"))
            .unwrap(),
        "pub const WHO: &str = \"run_a\";\n"
    );
    assert!(
        h.repo_workspace(REPO_A).join("c_only.rs").exists(),
        "run_c remains intact: {:?}",
        run_c
    );
}

#[test]
fn golden_5_safe_update_from_main_skips_active_run_and_rebases_conflicted_run_with_agent()
 {
    let mut h = DrivenHarness::with_repos(
        &[REPO_A],
        &[("base.txt", "base\n"), ("hot.rs", "v0_main\n")],
    );

    // Three Root runs:
    // - `run_clean`: idle, modifies `clean.rs`
    // - `run_conflict`: idle, modifies `hot.rs`
    // - `run_active`: mid-turn when `UpdateProjectFromMain` runs!
    let run_clean =
        h.start_root_run("«write repo-a/clean.rs::pub fn clean() {}»", REPO_A);
    let run_conflict =
        h.start_root_run("«write repo-a/hot.rs::from_run_conflict»", REPO_A);
    let run_active = h.start_root_run(
        "«gated gate_active_update repo-a/active.rs::pub fn active() {}»",
        REPO_A,
    );
    // Wait until the two idle runs finish and `run_active` is paused mid-turn.
    h.gates.gate("gate_active_update").wait_entered_blocking();
    assert!(h.host.is_running(&run_active));
    h.wait_until(|h| {
        let snap = h.snapshot();
        snap.runs.iter().any(|r| {
            r.run == run_clean
                && r.touched_repos.contains(&REPO_A.to_owned())
                && !r.running
        }) && snap.runs.iter().any(|r| {
            r.run == run_conflict
                && r.touched_repos.contains(&REPO_A.to_owned())
                && !r.running
        })
    });

    // Advance upstream `origin/main` with `upstream_new.rs` + conflicting `hot.rs`,
    // and fetch into the checkout (`repository.update`).
    let upstream = h.repos[REPO_A].upstream.clone();
    std::fs::write(upstream.join("upstream_new.rs"), "pub fn from_main() {}\n")
        .unwrap();
    std::fs::write(upstream.join("hot.rs"), "from_upstream_main\n").unwrap();
    git(&upstream, &["add", "."]);
    git(&upstream, &["commit", "--quiet", "-m", "upstream advance"]);

    let repository: Arc<dyn Repository> = h.repos[REPO_A].repository.clone();
    let updated = h
        .host
        .block_on(repository.update(Remote {
            url: upstream.to_str().unwrap().to_owned(),
            token: None,
        }))
        .unwrap();
    assert!(updated.changed());

    // Dispatch `UpdateProjectFromMain` while `run_active` is genuinely mid-turn!
    h.send(WorkspaceEvent::UpdateProjectFromMain {
        project: h.project.clone(),
    });
    h.wait_until(|h| !h.snapshot().origin_sync.main_conflicted_runs.is_empty());

    // Verify:
    // 1. `run_clean` rebased cleanly onto new `main` (not in `un_rebased_runs` or `main_conflicted_runs`).
    // 2. `run_conflict` was NOT force-rebased into conflicts; it is reported in `main_conflicted_runs`.
    // 3. `run_active` was safely skipped without disturbing its mid-turn execution.
    {
        let sync = &h.snapshot().origin_sync;
        assert!(
            !sync.un_rebased_runs.contains(&run_clean),
            "clean idle run rebased onto updated main: {sync:?}"
        );
        assert_eq!(
            sync.main_conflicted_runs,
            vec![(run_conflict.clone(), vec!["hot.rs".to_owned()])]
        );
    }

    // Let `run_active` finish its turn cleanly.
    h.gates.gate("gate_active_update").release();
    h.settle();
    assert!(h.repo_workspace(REPO_A).join("active.rs").exists());
    assert!(h.repo_workspace(REPO_A).join("upstream_new.rs").exists());

    // Now dispatch `RebaseConflictedWorkspaceRun` for `run_conflict`: rebases onto `main`
    // and runs an agent turn that resolves `hot.rs` and commits!
    h.send(WorkspaceEvent::RebaseConflictedWorkspaceRun {
        project: h.project.clone(),
        run: run_conflict.clone(),
    });
    h.settle();
    h.wait_until(|h| {
        h.snapshot().origin_sync.main_conflicted_runs.is_empty()
            && !h
                .snapshot()
                .origin_sync
                .un_rebased_runs
                .contains(&run_conflict)
    });

    assert!(h.snapshot().conflicts.is_empty());
    assert_eq!(
        std::fs::read_to_string(h.repo_workspace(REPO_A).join("hot.rs"))
            .unwrap(),
        "rebased_and_resolved\n"
    );
}

#[test]
fn manual_workspace_conflict_resolution_works_without_agent() {
    let mut h = DrivenHarness::single_repo();
    let _run_a = h.start_root_run(
        "«write repo-a/shared.rs::pub fn v() -> i32 { 1 }\n»",
        REPO_A,
    );
    let _run_b = h.start_root_run(
        "«write repo-a/shared.rs::pub fn v() -> i32 { 2 }\n»",
        REPO_A,
    );
    h.settle();
    h.wait_until(|h| h.snapshot().conflicts.len() == 1);
    assert_eq!(
        h.snapshot().conflicts[0].resolution_state,
        heiko_ui_state::project_workspace::ConflictResolutionState::Unresolved
    );

    // Also create an unrelated dirty file that MUST survive manual resolution (#9).
    std::fs::write(h.repo_workspace(REPO_A).join("keep.txt"), "keep me\n")
        .unwrap();
    // User manually resolves `shared.rs` on disk.
    std::fs::write(
        h.repo_workspace(REPO_A).join("shared.rs"),
        "pub fn v() -> i32 { 3 }\n",
    )
    .unwrap();
    h.send(WorkspaceEvent::RefreshProjectWorkspace {
        project: h.project.clone(),
    });
    h.settle();
    assert_eq!(
        h.snapshot().conflicts[0].resolution_state,
        heiko_ui_state::project_workspace::ConflictResolutionState::ReadyToApply
    );

    h.send(WorkspaceEvent::ApplyManualWorkspaceResolution {
        project: h.project.clone(),
        repo: REPO_A.into(),
        path: "shared.rs".into(),
        choice:
            heiko_ui_state::project_workspace::ManualConflictChoice::WorkingCopy,
    });
    h.settle();

    let snap = h.snapshot();
    assert!(snap.conflicts.is_empty());
    assert_eq!(
        snap.dirty_files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        vec!["keep.txt"]
    );
    assert_eq!(
        std::fs::read_to_string(h.repo_workspace(REPO_A).join("shared.rs"))
            .unwrap(),
        "pub fn v() -> i32 { 3 }\n"
    );
}

#[test]
fn queued_move_applies_only_pinned_patch_and_keeps_later_edits_in_workspace() {
    let mut h = DrivenHarness::single_repo();
    let target = h.start_root_run(
        "«gated gate_pin_queue repo-a/target.rs::pub fn t() {}\n»",
        REPO_A,
    );
    h.gates.gate("gate_pin_queue").wait_entered_blocking();
    assert!(h.host.is_running(&target));

    // Confirm file A = "v1\n" and queue MoveWorkspaceToRun while target is running.
    std::fs::write(h.repo_workspace(REPO_A).join("a.txt"), "v1\n").unwrap();
    h.send(WorkspaceEvent::MoveWorkspaceToRun {
        project: h.project.clone(),
        target_run: target.clone(),
        title: "feat: move pinned a v1".into(),
        request: None,
    });
    h.wait_until(|h| h.snapshot().queued_route.is_some());

    // While target is still running, create file B and edit file A -> "v2\n".
    std::fs::write(h.repo_workspace(REPO_A).join("b.txt"), "later b\n")
        .unwrap();
    std::fs::write(h.repo_workspace(REPO_A).join("a.txt"), "v2\n").unwrap();

    // Release target's turn and let the queued route drain!
    h.gates.gate("gate_pin_queue").release();
    h.settle();
    h.wait_until(|h| h.snapshot().queued_route.is_none());

    // Target run's committed head must have ONLY `a.txt` = "v1\n" (and NOT `b.txt` or "v2\n")!
    let target_head = h.repos[REPO_A]
        .checkout
        .blocking()
        .head(&Head::Run(target.clone()))
        .unwrap()
        .expect("target run head");
    let target_files: HashMap<String, Vec<u8>> = h.repos[REPO_A]
        .checkout
        .blocking()
        .files_under(&target_head, "")
        .unwrap()
        .into_iter()
        .collect();
    assert_eq!(
        target_files.get("a.txt").map(Vec::as_slice),
        Some(b"v1\n".as_slice())
    );
    assert!(!target_files.contains_key("b.txt"));

    // Later edits (`a.txt` = "v2\n" and `b.txt`) must remain in Your changes!
    assert_eq!(
        std::fs::read_to_string(h.repo_workspace(REPO_A).join("a.txt"))
            .unwrap(),
        "v2\n"
    );
    assert_eq!(
        std::fs::read_to_string(h.repo_workspace(REPO_A).join("b.txt"))
            .unwrap(),
        "later b\n"
    );
    let dirty_paths: Vec<&str> = h
        .snapshot()
        .dirty_files
        .iter()
        .map(|f| f.path.as_str())
        .collect();
    assert!(dirty_paths.contains(&"a.txt"));
    assert!(dirty_paths.contains(&"b.txt"));
}

#[test]
fn omitted_large_files_surface_clear_notice_on_oversized_only_and_mixed_move() {
    let mut h = DrivenHarness::single_repo();
    let run_a =
        h.start_root_run("«write repo-a/a.rs::pub fn a() {}\n»", REPO_A);
    h.settle();

    // Oversized-only (> 1 MiB default limit):
    std::fs::write(
        h.repo_workspace(REPO_A).join("huge.bin"),
        vec![b'z'; 1024 * 1024 + 1],
    )
    .unwrap();
    h.send(WorkspaceEvent::MoveWorkspaceToRun {
        project: h.project.clone(),
        target_run: run_a.clone(),
        title: "chore: move huge".into(),
        request: None,
    });
    h.settle();
    let snap = h.snapshot();
    assert_eq!(snap.omitted_large_files.len(), 1);
    assert_eq!(snap.omitted_large_files[0].path, "huge.bin");
    let notice = snap.last_notice.as_deref().unwrap_or_default();
    assert!(
        notice.contains("huge.bin") && notice.contains("snapshot limit"),
        "expected omission notice, got: {notice:?}"
    );
    assert!(!notice.contains("No local changes"));

    // Mixed-size: add a small file alongside huge.bin -> small moves, notice still warns about huge.bin.
    std::fs::write(h.repo_workspace(REPO_A).join("small.txt"), "hello\n")
        .unwrap();
    h.send(WorkspaceEvent::MoveWorkspaceToRun {
        project: h.project.clone(),
        target_run: run_a,
        title: "chore: mixed move".into(),
        request: None,
    });
    h.settle();
    let snap2 = h.snapshot();
    let notice2 = snap2.last_notice.as_deref().unwrap_or_default();
    assert!(
        notice2.contains("huge.bin") && notice2.contains("omitted"),
        "mixed move must still warn about omitted oversized file, got: {notice2:?}"
    );
}

#[test]
fn bounded_workspace_diff_truncates_giant_line_and_stays_under_wire_cap() {
    let mut h = DrivenHarness::single_repo();
    let giant_line = "a".repeat(200_000);
    std::fs::write(h.repo_workspace(REPO_A).join("giant.json"), &giant_line)
        .unwrap();
    h.send(WorkspaceEvent::RefreshProjectWorkspace {
        project: h.project.clone(),
    });
    h.settle();

    let snap = h.snapshot();
    let dirty = snap
        .dirty_files
        .iter()
        .find(|f| f.path == "giant.json")
        .expect("giant.json dirty");
    let diff = dirty.diff.as_ref().expect("bounded preview diff");
    assert!(diff.truncated, "giant single line must be marked truncated");
    let cbor = heiko_crdt::canonical::encode(&HostUpdate::ProjectWorkspace(
        Box::new(snap.clone()),
    ))
    .unwrap();
    assert!(
        cbor.len() < 128 * 1024,
        "wire snapshot must stay far below 16 MiB cap, got {} bytes",
        cbor.len()
    );
}

#[test]
fn broken_repo_refresh_failure_is_isolated_into_repo_errors_and_healthy_repo_updates()
 {
    let mut h = DrivenHarness::two_repos();
    // Corrupt repo-b's workspace directory by replacing its `.jj` with a file
    // so `refresh_megamerge` fails for repo-b while repo-a stays healthy.
    let broken_jj = h.repo_workspace(REPO_B).join(".jj");
    std::fs::remove_dir_all(&broken_jj).unwrap();
    std::fs::write(&broken_jj, "corrupt").unwrap();

    // Edit a file in healthy repo-a.
    std::fs::write(h.repo_workspace(REPO_A).join("healthy.txt"), "ok\n")
        .unwrap();
    h.send(WorkspaceEvent::RefreshProjectWorkspace {
        project: h.project.clone(),
    });
    h.settle();

    let snap = h.snapshot();
    assert!(
        snap.repo_errors.iter().any(|(repo, _)| repo == REPO_B),
        "broken repo-b must be surfaced in repo_errors: {:?}",
        snap.repo_errors
    );
    assert!(
        snap.dirty_files
            .iter()
            .any(|f| f.repo == REPO_A && f.path == "healthy.txt"),
        "healthy repo-a must still refresh cleanly despite repo-b failure"
    );
}

#[test]
fn resolve_with_agent_does_not_fold_on_provider_error_and_re_enables_action() {
    let mut h = DrivenHarness::single_repo();
    let _run_a = h.start_root_run(
        "«write repo-a/shared.rs::pub fn v() -> i32 { 1 }\n»",
        REPO_A,
    );
    let _run_b = h.start_root_run(
        "«write repo-a/shared.rs::pub fn v() -> i32 { 2 }\n»",
        REPO_A,
    );
    h.settle();
    h.wait_until(|h| h.snapshot().conflicts.len() == 1);

    // Inject provider failure AFTER the agent writes a partial edit.
    h.fail_resolve
        .store(true, std::sync::atomic::Ordering::SeqCst);
    h.send(WorkspaceEvent::ResolveWorkspaceConflictsWithAgent {
        project: h.project.clone(),
        model: ModelChoice::default(),
    });
    h.settle();
    h.wait_until(|h| {
        let snap = h.snapshot();
        !snap.resolving_with_agent && snap.last_notice.is_some()
    });

    let snap = h.snapshot();
    assert!(
        !snap.resolving_with_agent,
        "resolving_with_agent must reset and publish immediately on failure"
    );
    assert_eq!(
        snap.conflicts.len(),
        1,
        "conflict must NOT be folded into M after StopReason::Error"
    );
    assert!(
        snap.last_notice
            .as_deref()
            .unwrap_or_default()
            .contains("No resolutions were applied"),
        "notice must explain that resolution was not applied: {:?}",
        snap.last_notice
    );
}

#[test]
fn update_from_main_reports_real_upstream_lag_when_active_run_is_skipped() {
    let mut h = DrivenHarness::single_repo();
    let run_active = h.start_root_run(
        "«write repo-a/active.rs::pub fn active() -> i32 { 1 }\n»",
        REPO_A,
    );
    h.settle();

    // Advance upstream main by 2 commits and fetch.
    let upstream = h.repos[REPO_A].upstream.clone();
    std::fs::write(upstream.join("m1.txt"), "m1\n").unwrap();
    git(&upstream, &["add", "."]);
    git(&upstream, &["commit", "--quiet", "-m", "main 1"]);
    std::fs::write(upstream.join("m2.txt"), "m2\n").unwrap();
    git(&upstream, &["add", "."]);
    git(&upstream, &["commit", "--quiet", "-m", "main 2"]);
    let repository: Arc<dyn Repository> = h.repos[REPO_A].repository.clone();
    h.host
        .block_on(repository.update(Remote {
            url: upstream.to_str().unwrap().to_owned(),
            token: None,
        }))
        .unwrap();

    // Refresh without rebasing `run_active`: must report real lag!
    h.send(WorkspaceEvent::RefreshProjectWorkspace {
        project: h.project.clone(),
    });
    h.settle();
    let sync = &h.snapshot().origin_sync;
    assert!(
        !sync.up_to_date,
        "un-rebased run must set up_to_date = false"
    );
    assert_eq!(sync.behind_commits, 2);
    assert_eq!(sync.un_rebased_runs, vec![run_active]);
}

#[test]
fn stale_discard_confirmation_preserves_new_disk_edits_under_lock() {
    let mut h = DrivenHarness::single_repo();
    h.send(WorkspaceEvent::RefreshProjectWorkspace {
        project: h.project.clone(),
    });
    h.settle();

    // 1. User writes `draft.rs` and reviews the snapshot before clicking Discard.
    let draft_path = h.repo_workspace(REPO_A).join("draft.rs");
    std::fs::write(&draft_path, "pub fn v1() {}\n").unwrap();
    h.send(WorkspaceEvent::RefreshProjectWorkspace {
        project: h.project.clone(),
    });
    h.settle();
    let reviewed = h.snapshot();
    assert_eq!(reviewed.dirty_files.len(), 1);
    let expected = reviewed.discard_scope();
    assert!(
        expected.repo_identities.contains_key(REPO_A),
        "snapshot must populate repo_edit_identities for discard binding"
    );

    // 2. Between confirmation and host execution, a new disk edit lands!
    let extra_path = h.repo_workspace(REPO_A).join("extra.rs");
    std::fs::write(&extra_path, "pub fn keep_me() {}\n").unwrap();

    // 3. Stale confirmation must be rejected under op_lock, preserving both edits.
    h.send(WorkspaceEvent::DiscardWorkspaceEdits {
        project: h.project.clone(),
        expected: Some(expected),
    });
    h.settle();

    assert_eq!(
        std::fs::read_to_string(&extra_path).unwrap(),
        "pub fn keep_me() {}\n",
        "stale discard confirmation must preserve new disk edits"
    );
    let updated = h.snapshot();
    assert_eq!(updated.dirty_files.len(), 2);
    assert!(
        updated
            .last_notice
            .as_deref()
            .unwrap_or_default()
            .contains("review the latest changes"),
        "expected stale discard notice, got {:?}",
        updated.last_notice
    );

    // 4. Confirming with the fresh scope cleanly discards all edits.
    let fresh_expected = updated.discard_scope();
    h.send(WorkspaceEvent::DiscardWorkspaceEdits {
        project: h.project.clone(),
        expected: Some(fresh_expected),
    });
    h.settle();
    assert!(h.snapshot().dirty_files.is_empty());
    assert!(!extra_path.exists());
}
