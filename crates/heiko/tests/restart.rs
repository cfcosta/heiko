//! What a host finishes as it starts, for what the last one left when
//! it closed: a host over the same store, repository list and checkout
//! stands for heiko started again.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::path::PathBuf;

use heiko_agent::{agent::Agent, tool::RunId};
use heiko_testing::scripted::ScriptedModel;
use heiko_ui::host::Host;
use heiko_vcs::Checkout;

use crate::common::{
    host::{
        REPO,
        checkout_with_readme,
        finish_run,
        host_in,
        jj_repo,
        runtime,
        stamp_forge_on_project_list,
        start_and_finish,
    },
    vcs_commit,
};

/// What outlives a host: its store, repository list and checkout.
struct Disk {
    dir: tempfile::TempDir,
    _src: tempfile::TempDir,
    checkout: Checkout,
}

impl Disk {
    fn new() -> Self {
        let src = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let checkout = checkout_with_readme(src.path(), &dir.path().join("p"));
        Self {
            dir,
            _src: src,
            checkout,
        }
    }

    fn db(&self) -> PathBuf {
        self.dir.path().join("runs.db")
    }

    /// A host started on what is on disk, as heiko starts.
    fn start(
        &self,
        llm: ScriptedModel,
    ) -> (Host, heiko_ui::host::SessionEvents) {
        let rt = runtime();
        let store = rt.block_on(heiko_store_sqlite::open(self.db())).unwrap();
        let root = self.dir.path();
        // heiko lists only repositories from GitHub, as this one stands
        // for: so the list keeps its main chat across starts.
        stamp_forge_on_project_list(root);
        let (host, events) =
            host_in(root, rt, store, Agent::new(llm).name("coder"));
        (
            host.with_repository(REPO, jj_repo(self.checkout.clone())),
            events,
        )
    }

    fn with_store<F, Fut, T>(&self, f: F) -> T
    where
        F: FnOnce(heiko_store::Store) -> Fut,
        Fut: std::future::Future<Output = T>,
    {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let store = heiko_store_sqlite::open(self.db()).await.unwrap();
            f(store).await
        })
    }
}

/// A chat on `prompt` that writes and commits `file`.
fn chat(
    host: &Host,
    events: &mut heiko_ui::host::SessionEvents,
    prompt: &str,
) -> RunId {
    start_and_finish(host, events, prompt)
}

/// A chat's script: it writes `file` in the repository, mounted in its
/// project workspace as `repo/` (ADR 0076), and commits it.
fn writes(llm: ScriptedModel, file: &str) -> ScriptedModel {
    let path = format!("{REPO}/{file}");
    let write = serde_json::json!({ "path": path, "content": "x\n" });
    let commit = vcs_commit(&format!("feat: {file}"));
    llm.turn(|t| t.tool_call("write", write))
        .turn(|t| t.tool_call("codemode", commit))
        .turn(|t| t.text("done"))
}

impl Disk {
    /// The run `run` as the store has it, read from a store of its own.
    fn record(&self, run: &RunId) -> heiko_store::RunRecord {
        self.with_store(|store| async move {
            store.run(&run.0).await.unwrap().unwrap()
        })
    }

    /// Leaves `run` `running` in the store, as a heiko that closed during
    /// its turn did.
    fn leave_running(&self, run: &RunId) {
        self.with_store(|store| async move {
            store.reopen_run(&run.0, "gpt-6-luna").await.unwrap();
        });
    }
}

/// A run heiko closed during stays `running` in the store until heiko starts
/// again, which marks it interrupted: history shows it so. Resumed, it
/// goes on in the workspace it has, told it was cut off.
#[test]
fn a_run_cut_off_by_a_restart_is_interrupted_and_resumes() {
    use heiko_ui_state::view::RunStatus;
    let disk = Disk::new();
    let (host, mut events) = disk.start(writes(ScriptedModel::new(), "a.txt"));
    let run = chat(&host, &mut events, "write a");
    let dir = host.block_on(host.workspace(&run)).unwrap();
    drop(host);
    disk.leave_running(&run);
    std::fs::write(dir.join(REPO).join("half.txt"), "the cut-off turn's\n")
        .unwrap();

    let commit = vcs_commit("feat: the cut-off turn");
    let llm = ScriptedModel::new()
        .turn(|t| t.text("picking up"))
        .turn(|t| t.tool_call("codemode", commit))
        .turn(|t| t.text("done"));
    let (host, mut events) = disk.start(llm.clone());
    assert!(matches!(
        disk.record(&run).completion,
        Some(heiko_store::Completion::Interrupted { .. })
    ));
    let view = host
        .block_on(host.history())
        .unwrap()
        .into_iter()
        .find(|view| view.id == run)
        .unwrap();
    assert_eq!(view.status, RunStatus::Interrupted);
    assert!(!view.status.is_live());
    assert!(
        dir.join(REPO).join("half.txt").exists(),
        "an open chat keeps its files"
    );

    // Only a run heiko cut off resumes so.
    let finished = host
        .block_on(host.history())
        .unwrap()
        .into_iter()
        .find(|view| view.id != run && !view.status.is_live())
        .map(|view| view.id);
    if let Some(finished) = finished {
        assert!(host.block_on(host.resume_cut_off(&finished)).is_err());
    }
    host.block_on(host.resume_cut_off(&run)).unwrap();
    finish_run(&host, &mut events, &run);
    assert_eq!(host.block_on(host.workspace(&run)).unwrap(), dir);
    // The first request after the restart ends on heiko's message.
    let asked = llm.requests();
    let told = asked[0].transcript.last().unwrap();
    let told = serde_json::to_string(told).unwrap();
    assert!(
        told.contains("heiko closed while you were working"),
        "{told}"
    );
    assert!(matches!(
        disk.record(&run).completion,
        Some(heiko_store::Completion::Done { .. })
    ));
    assert!(
        host.block_on(host.resume_cut_off(&run)).is_err(),
        "not cut off any more"
    );
}

#[test]
fn startup_preserves_a_workspace_missing_its_session_record() {
    let disk = Disk::new();
    let checkout = disk.checkout.blocking();
    let name = RunId("pending".into()).storage_key();
    let vcs = checkout
        .add_workspace(&name, &checkout.trunk().unwrap())
        .unwrap();
    let path = vcs.root().join("draft.txt");
    std::fs::write(&path, "pending edit").unwrap();
    drop(vcs);

    // A missing row gives no authority to destroy files. This can
    // happen after a crash or while another host starts a session.
    let (host, events) = disk.start(ScriptedModel::new());
    let (host, mut channels) = host.drive(events);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while host.busy() {
        while channels.updates_rx.try_recv().is_ok() {}
        assert!(std::time::Instant::now() < until, "startup did not settle");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    channels.closed.cancel();
    drop(channels);
    host.detach();

    assert!(
        checkout.workspaces().unwrap().contains(&name),
        "workspace forgotten"
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), "pending edit");
}
