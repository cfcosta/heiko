//! What a host finishes as it starts, for what the last one left when
//! it closed: a host over the same store, repository list and checkout
//! stands for heiko started again.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{path::PathBuf, time::Duration};

use heiko_agent::{agent::Agent, event::RunEvent, tool::RunId};
use heiko_store::{Entry, TurnUsage};
use heiko_testing::{git::git, scripted::ScriptedModel};
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostConfig},
};
use heiko_ui_remote::models::ModelChoice;
use heiko_vcs_host::{Checkout, Identity};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::common::LuauSettings as _;

const REPO: &str = "repo";
const WAIT: Duration = Duration::from_secs(60);

/// What outlives a host: its store, repository list and checkout.
struct Disk {
    dir: tempfile::TempDir,
    _src: tempfile::TempDir,
    checkout: Checkout,
}

impl Disk {
    fn new() -> Self {
        let src = tempfile::tempdir().unwrap();
        git(src.path(), &["init", "--quiet"]);
        std::fs::write(src.path().join("README.md"), "hello\n").unwrap();
        git(src.path(), &["add", "README.md"]);
        git(src.path(), &["commit", "--quiet", "-m", "first"]);
        let dir = tempfile::tempdir().unwrap();
        let checkout = heiko_vcs_host::CheckoutRepo::import(
            src.path().to_str().unwrap(),
            dir.path().join("p"),
            Identity::default(),
        )
        .map(Checkout::from)
        .unwrap();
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
    fn start(&self, llm: ScriptedModel) -> (Host, UnboundedReceiver<RunEvent>) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let store = runtime
            .block_on(heiko_store_sqlite::open(self.db()))
            .unwrap();
        let root = self.dir.path();
        // heiko lists only repositories from GitHub, as this one stands
        // for: so the list keeps its main chat across starts.
        let list = root.join("projects.json");
        if let Ok(text) = std::fs::read_to_string(&list) {
            let mut saved: serde_json::Value =
                serde_json::from_str(&text).unwrap();
            for repo in saved["repos"].as_array_mut().into_iter().flatten() {
                repo["forge"] = serde_json::json!("owner/repo");
            }
            std::fs::write(&list, saved.to_string()).unwrap();
        }
        let config = HostConfig {
            credentials: Credentials::new(root.join("config")),
            model: Some("gpt-6-luna".into()),
            store: self.db(),
            repos: root.join("repos"),
            settings: root.join("models.json"),
            project_list: root.join("projects.json"),
            home: Some(root.join("home")),
            services: Default::default(),
        };
        let agent = Agent::new(llm).name("coder");
        heiko::install();
        let (host, events) = Host::with_agent(runtime, agent, store, config);
        // Memory's pass after each run asks the model once more: these
        // scripts answer only the requests they write.
        let host = host.with_luau_settings(
            heiko_luau_plugins::names::MEMORY,
            serde_json::json!({ "after_each_run": false }),
        );
        (
            host.with_repository(
                REPO,
                std::sync::Arc::new(heiko_vcs_host::JjRepository::new(
                    self.checkout.clone(),
                    Identity::default(),
                )),
            ),
            events,
        )
    }

    /// Stores `entry` on `run`, as a host would have before it closed.
    fn store(&self, run: &RunId, entry: Entry) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let store = heiko_store_sqlite::open(self.db()).await.unwrap();
            store
                .append_turn(&run.0, &[entry], TurnUsage::default())
                .await
                .unwrap();
        });
    }
}

fn until_end(events: &mut UnboundedReceiver<RunEvent>) {
    let deadline = std::time::Instant::now() + WAIT;
    while std::time::Instant::now() < deadline {
        match events.try_recv() {
            Ok(RunEvent::RunEnd { .. }) => return,
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    panic!("the run did not end");
}

fn wait_until_done(host: &Host, run: &RunId) {
    let deadline = std::time::Instant::now() + WAIT;
    while host.is_running(run) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!host.is_running(run));
}

/// A chat on `prompt` that writes and commits `file`.
fn chat(
    host: &Host,
    events: &mut UnboundedReceiver<RunEvent>,
    prompt: &str,
) -> RunId {
    let view = host
        .block_on(host.start(prompt, &ModelChoice::default(), REPO))
        .unwrap();
    until_end(events);
    wait_until_done(host, &view.id);
    view.id
}

/// Forks `parent` at its latest turn with `prompt`, and waits for the
/// fork's turn to end.
fn forked(
    host: &Host,
    events: &mut UnboundedReceiver<RunEvent>,
    parent: &RunId,
    prompt: &str,
) -> RunId {
    let view = host
        .block_on(host.fork(parent, None, prompt, &ModelChoice::default()))
        .unwrap();
    until_end(events);
    wait_until_done(host, &view.id);
    view.id
}

/// A chat's script: it writes `file` in the repository, mounted in its
/// project workspace as `repo/` (ADR 0076), and commits it.
fn writes(llm: ScriptedModel, file: &str) -> ScriptedModel {
    let path = format!("{REPO}/{file}");
    let write = serde_json::json!({ "path": path, "content": "x\n" });
    let commit = crate::common::script_call(
        "vcs_commit",
        &serde_json::json!({ "message": format!("feat: {file}") }),
    );
    llm.turn(|t| t.tool_call("write", write))
        .turn(|t| t.tool_call("codemode", commit))
        .turn(|t| t.text("done"))
}

/// Started again, heiko sweeps what no open chat owns: a chat whose drop
/// was cut off after its record loses its workspace, head and commits,
/// and a workspace no run owns goes. An open chat, finished but not
/// landed, keeps its workspace and head, and goes on in them;
/// the main chat's clone stays.
#[test]
fn a_restart_sweeps_what_no_open_chat_owns() {
    let disk = Disk::new();
    let llm = writes(writes(ScriptedModel::new(), "kept.txt"), "cut.txt");
    let (host, mut events) = disk.start(llm);
    let kept = chat(&host, &mut events, "keep this");
    let cut = chat(&host, &mut events, "drop this");
    let kept_dir = host.block_on(host.workspace(&kept)).unwrap();
    let cut_dir = host.block_on(host.workspace(&cut)).unwrap();
    drop(host);
    // heiko closed as it dropped `cut`: its record is stored, nothing else.
    disk.store(
        &cut,
        Entry::Plugin {
            plugin: heiko_ui_remote::view::DROPPED_RECORD.to_owned(),
            body: "{}".into(),
        },
    );
    let trunk = disk.checkout.blocking().trunk().unwrap();
    disk.checkout
        .blocking()
        .add_workspace("stray-1", &trunk)
        .unwrap();
    let cut_head = disk
        .checkout
        .blocking()
        .head(&heiko_vcs_host::Head::Run(cut.clone()))
        .unwrap();
    assert!(cut_head.is_some());

    let llm = ScriptedModel::new().turn(|t| t.text("still here"));
    let (host, mut events) = disk.start(llm.clone());
    host.block_on(host.recover()).unwrap();
    let checkout = &disk.checkout;
    let workspaces = checkout.blocking().workspaces().unwrap();
    let kept_name = kept_dir.file_name().unwrap().to_str().unwrap();
    assert_eq!(workspaces, [kept_name]);
    assert!(kept_dir.join(REPO).join("kept.txt").exists());
    assert!(!cut_dir.exists());
    assert!(!checkout.workspace_dir("stray-1").exists());
    assert!(checkout.main_dir().to_owned().exists());
    assert_eq!(
        checkout.blocking().run_heads().unwrap(),
        [heiko_vcs_host::heads::run_head_name(&kept)]
    );
    assert_eq!(checkout.blocking().bookmarks("heiko/").unwrap().len(), 0);
    // The cut chat's commit is no longer on any stack: trunk's has not
    // got it, and sweeping again finds nothing.
    let trunk = checkout.blocking().trunk().unwrap();
    assert!(
        checkout
            .blocking()
            .file_at(&trunk, "cut.txt")
            .unwrap()
            .is_none()
    );
    host.block_on(host.recover()).unwrap();
    assert_eq!(checkout.blocking().workspaces().unwrap(), [kept_name]);

    // The open chat goes on where it was.
    host.block_on(host.resume(
        &kept,
        "anything else?",
        &ModelChoice::default(),
    ))
    .unwrap();
    until_end(&mut events);
    wait_until_done(&host, &kept);
    assert_eq!(host.block_on(host.workspace(&kept)).unwrap(), kept_dir);
    llm.assert_exhausted();
}

impl Disk {
    /// The run `run` as the store has it, read from a store of its own.
    fn record(&self, run: &RunId) -> heiko_store::RunRecord {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let store = heiko_store_sqlite::open(self.db()).await.unwrap();
            store.run(&run.0).await.unwrap().unwrap()
        })
    }

    /// Leaves `run` `running` in the store, as a heiko that closed during
    /// its turn did.
    fn leave_running(&self, run: &RunId) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let store = heiko_store_sqlite::open(self.db()).await.unwrap();
            store.reopen_run(&run.0, "gpt-6-luna").await.unwrap();
        });
    }
}

/// A run heiko closed during stays `running` in the store until heiko starts
/// again, which marks it interrupted: history shows it so. Resumed, it
/// goes on in the workspace it has, told it was cut off.
#[test]
fn a_run_cut_off_by_a_restart_is_interrupted_and_resumes() {
    use heiko_ui_remote::view::RunStatus;
    let disk = Disk::new();
    let (host, mut events) = disk.start(writes(ScriptedModel::new(), "a.txt"));
    let run = chat(&host, &mut events, "write a");
    let dir = host.block_on(host.workspace(&run)).unwrap();
    drop(host);
    disk.leave_running(&run);
    std::fs::write(dir.join(REPO).join("half.txt"), "the cut-off turn's\n")
        .unwrap();

    let commit = crate::common::script_call(
        "vcs_commit",
        &serde_json::json!({ "message": "feat: the cut-off turn" }),
    );
    let llm = ScriptedModel::new()
        .turn(|t| t.text("picking up"))
        .turn(|t| t.tool_call("codemode", commit))
        .turn(|t| t.text("done"));
    let (host, mut events) = disk.start(llm.clone());
    assert_eq!(disk.record(&run).status, heiko_store::Status::Interrupted);
    let view = host
        .block_on(host.history())
        .unwrap()
        .into_iter()
        .find(|view| view.id == run)
        .unwrap();
    assert_eq!(view.status, RunStatus::Interrupted);
    assert!(!view.status.is_live());
    host.block_on(host.recover()).unwrap();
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
    until_end(&mut events);
    wait_until_done(&host, &run);
    assert_eq!(host.block_on(host.workspace(&run)).unwrap(), dir);
    // The first request after the restart ends on heiko's message.
    let asked = llm.requests();
    let told = asked[0].transcript.last().unwrap();
    let told = serde_json::to_string(told).unwrap();
    assert!(
        told.contains("heiko closed while you were working"),
        "{told}"
    );
    assert_eq!(disk.record(&run).status, heiko_store::Status::Done);
    assert!(
        host.block_on(host.resume_cut_off(&run)).is_err(),
        "not cut off any more"
    );
}

/// A landed change as `ChangeInfo` says it, less its ids: description,
/// empty, conflict, bookmarks.
type ChangeSeen = (String, bool, bool, Vec<String>);

/// What a landing of a fork that wrote `a.txt` on its parent left, in
/// terms that do not hang on ids, which differ from one checkout to the
/// next.
#[derive(Debug, PartialEq)]
struct Landed {
    /// `a.txt` at the parent's head.
    on_parent: Option<Vec<u8>>,
    workspaces: usize,
    run_heads: usize,
    /// The parent's landing cards: the fork's title, and each change as
    /// `ChangeInfo` says it, less its ids.
    cards: Vec<(String, Vec<ChangeSeen>)>,
    /// The parent's links that a landing brought.
    landed_links: usize,
    /// How many changes the chat's ending says landed.
    ending: Option<usize>,
}

fn landed_state(
    disk: &Disk,
    host: &Host,
    main: &RunId,
    chat: &RunId,
) -> Landed {
    use heiko_ui_remote::view::{Ending, Item};
    let checkout = &disk.checkout;
    let head = checkout
        .blocking()
        .head(&heiko_vcs_host::Head::Run(main.clone()))
        .unwrap()
        .expect("the parent's head");
    let history = host.block_on(host.history()).unwrap();
    let main_view = history.iter().find(|view| view.id == *main).unwrap();
    let records = tokio::runtime::Runtime::new().unwrap().block_on(async {
        let store = heiko_store_sqlite::open(disk.db()).await.unwrap();
        store
            .plugin_entries(&main.0, heiko_ui_plugin::vcs::WORKSPACE_PLUGIN)
            .await
            .unwrap()
    });
    Landed {
        on_parent: checkout
            .blocking()
            .file_at(&head, "a.txt")
            .unwrap()
            .map(|(bytes, _)| bytes),
        workspaces: checkout.blocking().workspaces().unwrap().len(),
        run_heads: checkout.blocking().run_heads().unwrap().len()
            + checkout.blocking().bookmarks("heiko/").unwrap().len(),
        cards: main_view
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Landed(card) => Some((
                    card.title.clone(),
                    card.changes
                        .iter()
                        .map(|info| {
                            (
                                info.description.clone(),
                                info.empty,
                                info.conflict,
                                // The chat's bookmark is named by its id.
                                info.bookmarks
                                    .iter()
                                    .map(|name| {
                                        name.replace(&*chat.0, "<chat>")
                                    })
                                    .collect(),
                            )
                        })
                        .collect(),
                )),
                _ => None,
            })
            .collect(),
        landed_links: records
            .iter()
            .filter_map(|(_, body)| heiko_ui_plugin::vcs::Link::parse(body))
            .filter(|link| link.from.as_deref() == Some(&*chat.0))
            .count(),
        ending: match host.block_on(host.ending_of(chat)).unwrap() {
            Some(Ending::Landed { changes, .. }) => Some(changes),
            _ => None,
        },
    }
}

/// A fork landed on its parent, with heiko closing after `cut` (never,
/// when `None`), then started again: what the landing left once the
/// start finished it.
fn land_cut_off(cut: Option<heiko_ui::host::LandingStep>) -> Landed {
    let disk = Disk::new();
    let llm = writes(ScriptedModel::new().turn(|t| t.text("started")), "a.txt");
    let (host, mut events) = disk.start(llm);
    let main = chat(&host, &mut events, "main");
    let chat = forked(&host, &mut events, &main, "write a");
    host.cut_landing_after(cut);
    let landed = host.block_on(host.land(&chat));
    assert_eq!(landed.is_ok(), cut.is_none(), "{landed:?}");
    drop(host);

    let (host, _events) = disk.start(ScriptedModel::new());
    let finished = host.block_on(host.recover()).unwrap();
    use heiko_ui::host::LandingStep;
    match cut {
        // Once its record is stored, a landing is done but for tidying,
        // which the start's sweep does: there is nothing to tell.
        None | Some(LandingStep::Record | LandingStep::Workspace) => {
            assert!(finished.is_empty(), "{cut:?}")
        }
        Some(LandingStep::Intent | LandingStep::Restack) => {
            assert_eq!(finished.len(), 1, "{cut:?}");
            assert!(finished[0].recovered);
            assert_eq!(finished[0].title, "write a");
            // Its card in the parent says heiko finished it.
            let history = host.block_on(host.history()).unwrap();
            let view = history.iter().find(|view| view.id == main).unwrap();
            assert!(view.items.iter().any(|item| matches!(
                item,
                heiko_ui_remote::view::Item::Landed(card) if card.recovered
            )));
        }
    }
    // A landed chat takes no more messages, whatever cut it off.
    assert!(
        host.block_on(host.resume(&chat, "more", &ModelChoice::default()))
            .is_err()
    );
    // Starting again finds nothing left to finish.
    assert!(host.block_on(host.recover()).unwrap().is_empty());
    landed_state(&disk, &host, &main, &chat)
}

/// A landing cut off after any of its steps ends, once heiko starts again,
/// as one that ran whole: the parent has the fork's change at its head,
/// the same card and links, and the fork is landed, without a workspace
/// or a head of its own.
#[test]
fn a_landing_cut_off_at_any_step_finishes_at_start() {
    let whole = land_cut_off(None);
    assert_eq!(whole.on_parent.as_deref(), Some(&b"x\n"[..]));
    assert_eq!(whole.workspaces, 1, "the parent's");
    assert_eq!(whole.run_heads, 1, "the parent's");
    assert_eq!(whole.landed_links, 1);
    assert_eq!(whole.ending, Some(1));
    assert_eq!(whole.cards.len(), 1);
    for step in heiko_ui::host::LandingStep::ALL {
        assert_eq!(land_cut_off(Some(step)), whole, "cut after {step:?}");
    }
}
