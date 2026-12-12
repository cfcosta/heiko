//! An issue is work that changes code (ADR 0075): the host knows the
//! issue as an id on the run, and asks the plugin that keeps the
//! project's issues for the rest as a run starts, and again as each of
//! its steps ends while it has none.
//!
//! The model is a host with one repository and a plugin that keeps
//! issues in memory, with a tool that opens a run's issue, under the
//! person's and heiko's messages to the main chat, new runs on no issue
//! or a named one, runs that only read, runs whose agent opens their
//! issue or joins one, forks, and restarts. The plugin answers a start
//! as the contract says, or as one that breaks it would: another issue
//! than the one named, or nothing.
//!
//! The laws, after every step:
//!
//! - the main chat is a conversation, not work: it never has an issue,
//!   whatever is said in it and by whom, and the plugin never hears it;
//! - the plugin hears of each run that started exactly once, with the
//!   issue it was started on, the run it is a fork of, what it was asked
//!   and where;
//! - a run started on no issue has none until its agent opens one; one
//!   started on an issue, or a fork of a run that has one, has it from
//!   the start, when the plugin keeps to the contract;
//! - a fork works on its parent's issue, whatever the plugin answers;
//! - a run whose agent opens its issue, or joins one, works on that
//!   issue from that step on; one that only reads never gets one;
//! - the issue a run names is the same in its view, in the host and in
//!   history, and the same again after a restart.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, Once},
    time::{Duration, Instant},
};

use hegel::{HealthCheck, TestCase, generators as gs};
use heiko_agent::{
    agent::Agent,
    error::ToolError,
    event::RunEvent,
    tool::{AgentTool, RunId, ToolCtx, ToolOutput},
};
use heiko_testing::{git::git, scripted::ScriptedModel};
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostConfig},
};
use heiko_ui_plugin::{
    HostCx,
    HostHalf,
    Manifest,
    PluginInfo,
    ProjectCtx,
    ProjectId,
    RunCtx,
    RunLanded,
    RunStarted,
    UiPlugin,
};
use heiko_ui_state::models::ModelChoice;
use heiko_vcs::{Checkout, Identity};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::common::LuauSettings as _;

const NAME: &str = "tracker";
const REPO: &str = "repo";
const WAIT: Duration = Duration::from_secs(60);

/// How the tracker answers a run that started.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, hegel::PrettyPrintable,
)]
enum Mode {
    /// As the contract says: the issue the run was started on, or none.
    #[default]
    Kept,
    /// A new issue, whatever the run was started on.
    Other,
    /// Nothing, as a plugin that keeps no issues.
    Nothing,
}

/// A run the tracker heard start: in which project, and what it
/// answered.
#[derive(Debug, Clone)]
struct Heard {
    project: ProjectId,
    started: RunStarted,
    answered: Option<String>,
}

/// What the tracker keeps, in memory: the process has one registry, and
/// a test one host at a time.
#[derive(Debug, Default)]
struct Book {
    mode: Mode,
    made: u32,
    started: Vec<Heard>,
    landed: Vec<(ProjectId, RunLanded)>,
    /// The issue of each run the tracker gave one: by its start, or as
    /// its agent opened one.
    issues: BTreeMap<RunId, String>,
    /// How often the host asked again which issue a run works on.
    asked: usize,
}

static BOOK: Mutex<Book> = Mutex::new(Book {
    mode: Mode::Kept,
    made: 0,
    started: Vec::new(),
    landed: Vec::new(),
    issues: BTreeMap::new(),
    asked: 0,
});

/// Whether `started` is the host asking again which issue a run works
/// on by now, as each of its steps ends: it names nothing, and says
/// nothing was asked.
fn asks_again(started: &RunStarted) -> bool {
    started.issue.is_none()
        && started.parent.is_none()
        && started.text.is_empty()
}

/// The tool that opens the run's issue, as the agent calls it once its
/// work turns to changing code: a new one, or the one `id` names.
struct OpenIssue;

#[async_trait::async_trait]
impl AgentTool for OpenIssue {
    fn name(&self) -> &str {
        "issue_open"
    }
    fn description(&self) -> &str {
        "Opens this run's issue."
    }
    fn parameters(&self) -> &serde_json::Value {
        static SCHEMA: std::sync::LazyLock<serde_json::Value> =
            std::sync::LazyLock::new(|| {
                serde_json::json!({
                    "type": "object",
                    "properties": { "id": { "type": "string" } },
                })
            });
        &SCHEMA
    }
    async fn call(
        &self,
        args: serde_json::Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let mut book = book();
        if let Some(had) = book.issues.get(&ctx.run) {
            return Err(ToolError::Message(format!("works on {had} already")));
        }
        let id = match args["id"].as_str() {
            Some(id) => id.to_owned(),
            None => {
                book.made += 1;
                format!("is-{}", book.made)
            }
        };
        book.issues.insert(ctx.run.clone(), id.clone());
        Ok(ToolOutput::text(format!("opened {id}")))
    }
}

/// What the tracker adds to every run: the tool that opens its issue.
struct OpenIssues;

#[async_trait::async_trait]
impl heiko_agent::plugin::Plugin for OpenIssues {
    fn name(&self) -> &str {
        NAME
    }
    fn tools(&self) -> Vec<Arc<dyn AgentTool>> {
        vec![Arc::new(OpenIssue)]
    }
}

fn book() -> std::sync::MutexGuard<'static, Book> {
    BOOK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A plugin that keeps issues, in memory.
struct Tracker;

impl UiPlugin for Tracker {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        // Its tool that opens a run's issue.
        heiko_ui_plugin::Declaration::new()
            .seams(&[heiko_ui_plugin::Seam::Tools])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
    }
}

struct TrackerHost;

impl HostHalf for TrackerHost {
    type Plugin = Tracker;
    type Host = ();

    async fn agent_plugins(
        &self,
        _: &(),
        _: &RunCtx,
        _: &(),
    ) -> anyhow::Result<Vec<Box<dyn heiko_agent::plugin::Plugin>>> {
        Ok(vec![Box::new(OpenIssues)])
    }

    async fn catalog(&self, _: &(), _: &HostCx, _: &()) -> PluginInfo {
        PluginInfo::default()
    }

    async fn run_started(
        &self,
        _: &(),
        project: &ProjectCtx,
        started: &RunStarted,
        _: &HostCx,
    ) -> Option<String> {
        let mut book = book();
        // Asked again: the issue the run has by now, and nothing made.
        if asks_again(started) {
            book.asked += 1;
            return book.issues.get(&started.run).cloned();
        }
        let answered = if let Some(had) = book.issues.get(&started.run) {
            Some(had.clone())
        } else {
            match book.mode {
                Mode::Kept => started.issue.clone(),
                Mode::Nothing => None,
                Mode::Other => {
                    book.made += 1;
                    Some(format!("is-{}", book.made))
                }
            }
        };
        if let Some(answered) = &answered {
            book.issues.insert(started.run.clone(), answered.clone());
        }
        book.started.push(Heard {
            project: project.id.clone(),
            started: started.clone(),
            answered: answered.clone(),
        });
        answered
    }

    async fn run_landed(
        &self,
        _: &(),
        project: &ProjectCtx,
        landed: &RunLanded,
        _: &HostCx,
    ) {
        book().landed.push((project.id.clone(), landed.clone()));
    }
}

/// The app's plugins and the tracker: a process has one registry.
fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        heiko_ui_state::plugins::install(
            heiko::plugins().with(Tracker).host(TrackerHost),
        )
    });
}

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
        let checkout = heiko_vcs::CheckoutRepo::import(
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

    /// A host started on what is on disk, as heiko starts, on `agent`.
    fn start(&self, agent: Agent) -> (Host, UnboundedReceiver<RunEvent>) {
        install();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let store = runtime
            .block_on(heiko_store_sqlite::open(self.db()))
            .unwrap();
        let root = self.dir.path();
        // The tracker alone keeps issues here: the Luau plugin that does
        // is off, with those shipped off.
        let mut off = runtime
            .block_on(heiko_luau_plugins_host::built_in::default_disabled())
            .unwrap();
        off.insert(heiko_luau_plugins::names::ISSUES.to_owned());
        let disabled = root
            .join("plugins")
            .join(heiko_luau_plugins::NAME)
            .join("disabled.json");
        std::fs::create_dir_all(disabled.parent().unwrap()).unwrap();
        std::fs::write(disabled, serde_json::to_string(&off).unwrap()).unwrap();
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
                std::sync::Arc::new(heiko_vcs::JjRepository::new(
                    self.checkout.clone(),
                    Identity::default(),
                )),
            ),
            events,
        )
    }
}

/// Waits for `run`'s turn to end.
fn wait_until_done(
    host: &Host,
    events: &mut UnboundedReceiver<RunEvent>,
    run: &RunId,
) {
    let deadline = Instant::now() + WAIT;
    let mut ended = false;
    while !ended || host.is_running(run) {
        assert!(Instant::now() < deadline, "{} did not end", run.0);
        match events.try_recv() {
            Ok(RunEvent::RunEnd { run: over, .. }) => ended |= over == *run,
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(2)),
        }
    }
}

/// Who writes to the main chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, hegel::PrettyPrintable)]
enum Writer {
    Person,
    /// heiko, with a message of its own.
    Heiko,
}

/// A run the model knows: the issue it works on, and how often the
/// plugin was to hear it start.
#[derive(Debug, Clone)]
struct Known {
    id: RunId,
    issue: Option<String>,
    heard: usize,
}

/// A host, and what the model says of its runs.
struct Hosts {
    disk: Disk,
    llm: ScriptedModel,
    host: Option<Host>,
    events: Option<UnboundedReceiver<RunEvent>>,
    /// The main chat: never an issue, never heard.
    main: Known,
    /// Whether the main chat has a turn to fork from.
    main_spoke: bool,
    chats: Vec<Known>,
    said: u32,
}

impl Hosts {
    fn new() -> Self {
        *book() = Book::default();
        let disk = Disk::new();
        let llm = ScriptedModel::new();
        let (host, events) = disk.start(Agent::new(llm.clone()).name("coder"));
        // A top-level chat with nothing said in it yet, the one the
        // others fork from.
        let main = host.block_on(host.new_conversation(REPO)).unwrap().id;
        Self {
            disk,
            llm,
            host: Some(host),
            events: Some(events),
            main: Known {
                id: main,
                issue: None,
                heard: 0,
            },
            main_spoke: false,
            chats: Vec::new(),
            said: 0,
        }
    }

    fn host(&self) -> &Host {
        self.host.as_ref().expect("a host is started")
    }

    fn wait(&mut self, run: &RunId) {
        let host = self.host.as_ref().expect("a host is started");
        let events = self.events.as_mut().expect("a host is started");
        wait_until_done(host, events, run);
    }

    /// What the next message says, and no other does.
    fn words(&mut self) -> String {
        self.said += 1;
        format!("Do the thing, part {}.", self.said)
    }

    /// The last run the plugin heard start, which must be `run`.
    fn last_heard(&self, run: &RunId) -> Heard {
        let book = book();
        let heard = book.started.last().expect("the plugin heard a run");
        assert_eq!(&heard.started.run, run, "{:?}", book.started);
        heard.clone()
    }

    /// `who` writes `text` to the main chat, which writes a file and
    /// commits it: a turn to fork from. No plugin hears of it, and it
    /// gets no issue, however the plugin answers.
    fn write_to_main(&mut self, mode: Mode, who: Writer, text: &str) {
        book().mode = mode;
        let heard = book().started.len();
        self.said += 1;
        let file = format!("main-{}.txt", self.said);
        let write = serde_json::json!({ "path": file, "content": "x\n" });
        let commit = crate::common::script_call(
            "vcs_commit",
            &serde_json::json!({ "message": format!("feat: {file}") }),
        );
        let _ = self
            .llm
            .clone()
            .turn(|t| t.tool_call("write", write))
            .turn(|t| t.tool_call("codemode", commit))
            .turn(|t| t.text("done"));
        let main = self.main.id.clone();
        let host = self.host();
        let choice = ModelChoice::default();
        match who {
            Writer::Person => host.block_on(host.resume(&main, text, &choice)),
            Writer::Heiko => {
                host.block_on(host.resume_by_heiko(&main, text, &choice))
            }
        }
        .unwrap();
        self.wait(&main);
        self.main_spoke = true;
        assert_eq!(book().started.len(), heard, "no plugin hears it");
        let host = self.host();
        assert_eq!(host.block_on(host.issue_of(&main)), None);
    }

    /// The person writes to the main chat.
    fn say_to_main(&mut self, mode: Mode) {
        let text = self.words();
        self.write_to_main(mode, Writer::Person, &text);
    }

    /// A new run, on `given` or on none. With `opens`, its agent opens
    /// its issue in its first step, a new one or the one named: only a
    /// run started on none does.
    fn start_run(
        &mut self,
        mode: Mode,
        given: Option<String>,
        opens: Option<Option<String>>,
    ) {
        assert!(opens.is_none() || given.is_none());
        book().mode = mode;
        let text = self.words();
        let llm = self.llm.clone();
        let llm = match &opens {
            Some(id) => {
                let args = crate::common::script_call(
                    "issue_open",
                    &match id {
                        Some(id) => serde_json::json!({ "id": id }),
                        None => serde_json::json!({}),
                    },
                );
                llm.turn(|t| t.tool_call("codemode", args))
            }
            None => llm,
        };
        let _ = llm.turn(|t| t.text("done"));
        let host = self.host();
        let view = host
            .block_on(host.start_on(
                text.as_str(),
                &ModelChoice::default(),
                REPO,
                given.clone(),
            ))
            .unwrap();
        self.wait(&view.id);
        let heard = self.last_heard(&view.id);
        assert_eq!(
            heard.started,
            RunStarted {
                run: view.id.clone(),
                issue: given.clone(),
                parent: None,
                text,
                repo: REPO.to_owned(),
            }
        );
        // The plugin's answer, else what it was started on.
        let started = heard.answered.or(given.clone());
        if mode == Mode::Kept && opens.is_none() {
            assert_eq!(
                started, given,
                "it works on the issue it named, or none"
            );
        }
        assert_eq!(view.issue, started, "the view it starts with says so");
        // Its agent's issue, once it opened one.
        let issue = match &opens {
            Some(_) => {
                let opened = book().issues.get(&view.id).cloned();
                assert!(opened.is_some(), "its agent opened its issue");
                started.or(opened)
            }
            None => started,
        };
        self.chats.push(Known {
            id: view.id,
            issue,
            heard: 1,
        });
    }

    /// A run that ended goes on: its agent only reads, or turns to
    /// changing code and opens its issue, a new one or one `joins`
    /// names. A run that has an issue keeps it; one that has none gets
    /// the one its agent opened, and none from only reading.
    fn go_on(&mut self, at: usize, opens: Option<Option<String>>) {
        let known = self.chats[at].clone();
        let llm = self.llm.clone();
        let llm = match &opens {
            Some(id) => {
                let args = crate::common::script_call(
                    "issue_open",
                    &match id {
                        Some(id) => serde_json::json!({ "id": id }),
                        None => serde_json::json!({}),
                    },
                );
                llm.turn(|t| t.tool_call("codemode", args))
            }
            None => llm,
        };
        let _ = llm.turn(|t| t.text("read it all"));
        let text = self.words();
        let heard = book().started.len();
        let asked = book().asked;
        let host = self.host();
        host.block_on(host.resume(
            &known.id,
            text.as_str(),
            &ModelChoice::default(),
        ))
        .unwrap();
        self.wait(&known.id);
        assert_eq!(book().started.len(), heard, "going on is no start");
        if known.issue.is_none() {
            assert!(book().asked > asked, "the host asks as its steps end");
            if opens.is_some() {
                let opened = book().issues.get(&known.id).cloned();
                assert!(opened.is_some(), "its agent opened its issue");
                self.chats[at].issue = opened;
            }
        }
    }

    /// The person forks the main chat.
    fn fork_main(&mut self, mode: Mode) {
        book().mode = mode;
        let text = self.words();
        let main = self.main.id.clone();
        if !self.main_spoke {
            // Nothing to fork from: no run starts, and no plugin hears.
            let heard = book().started.len();
            let host = self.host();
            let refused = host.block_on(host.fork(
                &main,
                None,
                text.as_str(),
                &ModelChoice::default(),
            ));
            assert!(refused.is_err());
            assert_eq!(book().started.len(), heard);
            return;
        }
        let _ = self.llm.clone().turn(|t| t.text("done"));
        let host = self.host();
        let view = host
            .block_on(host.fork(
                &main,
                None,
                text.as_str(),
                &ModelChoice::default(),
            ))
            .unwrap();
        self.wait(&view.id);
        let heard = self.last_heard(&view.id);
        assert_eq!(
            heard.started,
            RunStarted {
                run: view.id.clone(),
                issue: None,
                parent: Some(main),
                text,
                repo: REPO.to_owned(),
            }
        );
        // The main chat has no issue to give it: the plugin's answer,
        // none when it keeps to the contract.
        let issue = heard.answered;
        if mode == Mode::Kept {
            assert_eq!(issue, None, "a fork of a run with no issue has none");
        }
        assert_eq!(view.issue, issue, "the view it starts with says so");
        self.chats.push(Known {
            id: view.id,
            issue,
            heard: 1,
        });
    }

    /// heiko closes and starts again.
    fn restart(&mut self) {
        drop(self.events.take());
        drop(self.host.take());
        let (host, events) =
            self.disk.start(Agent::new(self.llm.clone()).name("coder"));
        self.host = Some(host);
        self.events = Some(events);
    }

    /// The host has the issue of each run the model does, in every place
    /// it says it, and the plugin heard each start as often as it should.
    fn check(&self) {
        let host = self.host();
        let history = host.block_on(host.history()).unwrap();
        let book = book();
        for known in std::iter::once(&self.main).chain(&self.chats) {
            let id = &known.id;
            assert_eq!(
                host.block_on(host.issue_of(id)),
                known.issue,
                "{}'s issue, as the host has it",
                id.0
            );
            let view = history
                .iter()
                .find(|view| &view.id == id)
                .unwrap_or_else(|| panic!("{} is not in history", id.0));
            assert_eq!(view.issue, known.issue, "{}'s issue, stored", id.0);
            assert_eq!(view.info().issue, known.issue);
            let heard: Vec<&Heard> = book
                .started
                .iter()
                .filter(|heard| &heard.started.run == id)
                .collect();
            assert_eq!(heard.len(), known.heard, "{}: {heard:?}", id.0);
            for heard in heard {
                assert_eq!(heard.project, view.project, "in its project");
            }
        }
        assert_eq!(self.main.issue, None, "the main chat has no issue");
        assert_eq!(
            book.started.len(),
            self.main.heard + self.chats.len(),
            "the plugin heard no other run start"
        );
        self.llm.assert_exhausted();
    }

    /// An issue for a new run to name: one a run works on, or one no
    /// plugin made.
    fn draw_issue(&self, tc: &TestCase) -> Option<String> {
        let mut known: Vec<Option<String>> = std::iter::once(&self.main)
            .chain(&self.chats)
            .filter_map(|known| known.issue.clone())
            .map(Some)
            .collect();
        known.push(Some("is-elsewhere".to_owned()));
        known.push(None);
        known.push(None);
        tc.draw(gs::sampled_from(known))
    }
}

/// Mostly as the contract says.
fn draw_mode(tc: &TestCase) -> Mode {
    tc.draw(gs::sampled_from(vec![
        Mode::Kept,
        Mode::Kept,
        Mode::Kept,
        Mode::Other,
        Mode::Nothing,
    ]))
}

#[hegel::state_machine]
impl Hosts {
    #[rule(weight = 3)]
    fn someone_writes_to_main(&mut self, tc: TestCase) {
        let mode = draw_mode(&tc);
        let who = tc.draw(gs::sampled_from(vec![
            Writer::Person,
            Writer::Person,
            Writer::Heiko,
        ]));
        let text = self.words();
        self.write_to_main(mode, who, &text);
    }

    #[rule(weight = 4)]
    fn a_run_starts(&mut self, tc: TestCase) {
        let mode = draw_mode(&tc);
        let given = self.draw_issue(&tc);
        let opens = match given {
            None if tc.draw(gs::booleans()) => Some(self.draw_issue(&tc)),
            _ => None,
        };
        self.start_run(mode, given, opens);
    }

    /// A run goes on: it reads, or opens its issue or joins one.
    #[rule(weight = 4)]
    fn a_run_goes_on(&mut self, tc: TestCase) {
        if self.chats.is_empty() {
            return;
        }
        let at = tc.draw(gs::integers().max_value(self.chats.len() - 1));
        let opens = tc.draw(gs::booleans()).then(|| self.draw_issue(&tc));
        self.go_on(at, opens);
    }

    #[rule(weight = 3)]
    fn the_person_forks_main(&mut self, tc: TestCase) {
        let mode = draw_mode(&tc);
        self.fork_main(mode);
    }

    #[rule(weight = 2)]
    fn close_and_start_again(&mut self, _tc: TestCase) {
        self.restart();
    }

    #[invariant]
    fn every_run_names_its_issue(&mut self, _tc: TestCase) {
        self.check();
    }
}

fn run(tc: TestCase, steps: i64) {
    let hosts = Hosts::new();
    hosts.check();
    hegel::stateful::machine(hosts).steps(steps).run(tc);
}

#[hegel::test(test_cases = 10, suppress_health_check = [HealthCheck::TooSlow])]
fn every_run_works_on_one_issue(tc: TestCase) {
    run(tc, 12);
}

#[hegel::test(
    profile = "nightly_slow",
    suppress_health_check = [HealthCheck::TooSlow]
)]
#[ignore = "nightly"]
fn every_run_works_on_one_issue_nightly(tc: TestCase) {
    run(tc, 30);
}

/// The whole of it once, by hand, with a plugin that keeps to the
/// contract: the main chat gets no issue at its messages; a new run gets
/// none, or the one it names; a fork of the main chat none; and each
/// names the same issue after a restart, when no plugin hears of them
/// again.
#[test]
fn runs_name_their_issues_across_a_restart() {
    let mut hosts = Hosts::new();
    hosts.check();
    hosts.say_to_main(Mode::Kept);
    hosts.say_to_main(Mode::Kept);
    assert_eq!((hosts.main.issue.clone(), book().started.len()), (None, 0));
    hosts.start_run(Mode::Kept, None, None);
    hosts.start_run(Mode::Kept, Some("is-1".into()), None);
    hosts.start_run(Mode::Kept, Some("is-elsewhere".into()), None);
    hosts.fork_main(Mode::Kept);
    let issues = |hosts: &Hosts| -> Vec<Option<String>> {
        hosts.chats.iter().map(|chat| chat.issue.clone()).collect()
    };
    let some = |id: &str| Some(id.to_owned());
    assert_eq!(
        issues(&hosts),
        [None, some("is-1"), some("is-elsewhere"), None]
    );
    hosts.check();
    hosts.restart();
    hosts.check();
    hosts.say_to_main(Mode::Kept);
    hosts.fork_main(Mode::Kept);
    assert_eq!(hosts.chats.last().unwrap().issue, None);
    hosts.check();
    assert_eq!(book().started.len(), 5);
}

/// The person's case: a run that only reads makes no issue, however
/// long it goes on; once its work turns to changing code its agent
/// opens one, and from that step the run works on it, in the host, in
/// history and after a restart. One that opens its issue in its first
/// step has it as that step ends, and one joins an issue there is.
#[test]
fn a_run_that_only_reads_makes_no_issue_then_opens_one_as_it_edits() {
    let mut hosts = Hosts::new();
    hosts.start_run(Mode::Kept, None, None);
    assert_eq!(hosts.chats[0].issue, None);
    hosts.go_on(0, None);
    hosts.go_on(0, None);
    assert_eq!(hosts.chats[0].issue, None, "reading makes no issue");
    hosts.check();
    hosts.go_on(0, Some(None));
    assert_eq!(hosts.chats[0].issue.as_deref(), Some("is-1"));
    hosts.check();
    hosts.restart();
    hosts.check();
    // It has one: opening again changes nothing.
    hosts.go_on(0, Some(None));
    assert_eq!(hosts.chats[0].issue.as_deref(), Some("is-1"));
    hosts.start_run(Mode::Kept, None, Some(None));
    assert_eq!(hosts.chats[1].issue.as_deref(), Some("is-2"));
    hosts.start_run(Mode::Kept, None, Some(Some("is-1".into())));
    assert_eq!(hosts.chats[2].issue.as_deref(), Some("is-1"));
    hosts.check();
    hosts.restart();
    hosts.check();
}

/// A fork of a run that has an issue works on it from the start: the
/// plugin hears it named, with the run it is a fork of.
#[test]
fn a_fork_of_a_run_with_an_issue_has_it_from_the_start() {
    let mut hosts = Hosts::new();
    book().mode = Mode::Kept;
    let write = serde_json::json!({ "path": "a.txt", "content": "x\n" });
    let commit = crate::common::script_call(
        "vcs_commit",
        &serde_json::json!({ "message": "feat: a.txt" }),
    );
    let _ = hosts
        .llm
        .clone()
        .turn(|t| t.tool_call("write", write))
        .turn(|t| t.tool_call("codemode", commit))
        .turn(|t| t.text("done"));
    let host = hosts.host();
    let parent = host
        .block_on(host.start_on(
            "write a",
            &ModelChoice::default(),
            REPO,
            Some("is-7".into()),
        ))
        .unwrap();
    hosts.wait(&parent.id);
    hosts.chats.push(Known {
        id: parent.id.clone(),
        issue: Some("is-7".into()),
        heard: 1,
    });
    let _ = hosts.llm.clone().turn(|t| t.text("tried"));
    let host = hosts.host();
    let fork = host
        .block_on(host.fork(
            &parent.id,
            None,
            "try it another way",
            &ModelChoice::default(),
        ))
        .unwrap();
    hosts.wait(&fork.id);
    let heard = hosts.last_heard(&fork.id);
    assert_eq!(heard.started.issue.as_deref(), Some("is-7"));
    assert_eq!(heard.started.parent.as_ref(), Some(&parent.id));
    assert_eq!(fork.issue.as_deref(), Some("is-7"), "from the start");
    hosts.chats.push(Known {
        id: fork.id,
        issue: Some("is-7".into()),
        heard: 1,
    });
    hosts.check();
    hosts.restart();
    hosts.check();
}

/// The case the person found: their first message in the project's main
/// chat made it an issue, titled with the message. The main chat is a
/// conversation: no plugin hears of it, and it has no issue, now, in
/// history, at heiko's own message, or after a restart.
#[test]
fn the_first_message_in_the_main_chat_makes_no_issue() {
    let mut hosts = Hosts::new();
    hosts.write_to_main(
        Mode::Kept,
        Writer::Person,
        "Hey, I want you to do an audit of the last 24h of changes.",
    );
    assert!(book().started.is_empty(), "{:?}", book().started);
    hosts.check();
    hosts.write_to_main(Mode::Kept, Writer::Heiko, "The landing finished.");
    hosts.check();
    hosts.restart();
    hosts.write_to_main(Mode::Kept, Writer::Person, "And the day before?");
    hosts.check();
    assert!(book().started.is_empty());
}

/// A fork of the main chat, which has no issue to give it, works on the
/// plugin's answer: a new issue, or none from a plugin that keeps none.
/// A run the plugin answers another issue for than the one it named
/// works on the plugin's: the plugin keeps the issues.
#[test]
fn a_fork_of_the_main_chat_works_on_the_plugins_answer() {
    let mut hosts = Hosts::new();
    hosts.say_to_main(Mode::Kept);
    hosts.fork_main(Mode::Other);
    assert_eq!(hosts.chats[0].issue.as_deref(), Some("is-1"));
    hosts.fork_main(Mode::Nothing);
    assert_eq!(hosts.chats[1].issue, None);
    hosts.start_run(Mode::Other, Some("is-1".into()), None);
    assert_eq!(hosts.chats[2].issue.as_deref(), Some("is-2"));
    hosts.check();
    hosts.restart();
    hosts.check();
}

/// With no plugin that keeps issues, a run works on the issue it was
/// started on, or on none.
#[test]
fn a_run_no_plugin_answers_for_keeps_the_issue_it_was_started_on() {
    let mut hosts = Hosts::new();
    hosts.say_to_main(Mode::Nothing);
    hosts.start_run(Mode::Nothing, None, None);
    hosts.start_run(Mode::Nothing, Some("is-7a20".into()), None);
    hosts.fork_main(Mode::Nothing);
    let issues: Vec<Option<&str>> = hosts
        .chats
        .iter()
        .map(|chat| chat.issue.as_deref())
        .collect();
    assert_eq!(issues, [None, Some("is-7a20"), None]);
    hosts.check();
    hosts.restart();
    hosts.check();
    hosts.say_to_main(Mode::Kept);
    assert_eq!(hosts.main.issue, None);
    hosts.check();
}

/// A fork that lands tells the plugins once, with the repository it
/// landed in, in its project.
#[test]
fn a_landing_tells_the_plugins_once() {
    let mut hosts = Hosts::new();
    book().mode = Mode::Kept;
    let write = serde_json::json!({ "path": "a.txt", "content": "x\n" });
    let commit = crate::common::script_call(
        "vcs_commit",
        &serde_json::json!({ "message": "feat: a.txt" }),
    );
    let _ = hosts
        .llm
        .clone()
        .turn(|t| t.text("started"))
        .turn(|t| t.tool_call("write", write))
        .turn(|t| t.tool_call("codemode", commit))
        .turn(|t| t.text("done"));
    let host = hosts.host();
    let parent = host
        .block_on(host.start("start", &ModelChoice::default(), REPO))
        .unwrap()
        .id;
    hosts.wait(&parent);
    let host = hosts.host();
    let view = host
        .block_on(host.fork(&parent, None, "write a", &ModelChoice::default()))
        .unwrap();
    let run = view.id.clone();
    hosts.wait(&run);
    assert!(book().landed.is_empty());
    let host = hosts.host();
    let landed = host.block_on(host.land(&run)).unwrap();
    assert_eq!(landed.changes.len(), 1);
    let heard = book().landed.clone();
    assert_eq!(
        heard,
        [(
            view.project.clone(),
            RunLanded {
                run,
                repos: vec![REPO.to_owned()],
                prs: Vec::new(),
                stage: None,
            }
        )]
    );
}

/// A sub-agent is the main chat's, which works on no issue: it works on
/// none either, and no plugin hears it start, now and after a restart.
#[test]
fn a_sub_agent_of_the_main_chat_works_on_no_issue() {
    *book() = Book::default();
    let disk = Disk::new();
    let main_llm = ScriptedModel::new()
        .turn(|t| {
            t.tool_call("spawn", serde_json::json!({ "task": "look around" }))
        })
        .turn(|t| t.text("it looks around"));
    let child_llm = ScriptedModel::new().turn(|t| t.text("nothing to see"));
    let agent = || {
        Agent::new(crate::host::Routed {
            main: main_llm.clone(),
            child: child_llm.clone(),
        })
        .name("coder")
    };
    let (host, mut events) = disk.start(agent());
    let main = host.block_on(host.new_conversation(REPO)).unwrap().id;
    host.block_on(host.resume(&main, "hand it off", &ModelChoice::default()))
        .unwrap();
    // Both end: main without waiting, the sub-agent once it is done.
    let deadline = Instant::now() + WAIT;
    let mut ended = Vec::new();
    while ended.len() < 2 {
        assert!(Instant::now() < deadline, "only {ended:?} ended");
        match events.try_recv() {
            Ok(RunEvent::RunEnd { run, .. }) => ended.push(run),
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(2)),
        }
    }
    let child = ended.into_iter().find(|run| *run != main).unwrap();
    assert!(host.is_sub_agent(&child));
    let issues = |host: &Host| {
        let history = host.block_on(host.history()).unwrap();
        let stored = |run: &RunId| {
            let view = history.iter().find(|view| &view.id == run).unwrap();
            view.issue.clone()
        };
        [
            host.block_on(host.issue_of(&main)),
            host.block_on(host.issue_of(&child)),
            stored(&main),
            stored(&child),
        ]
    };
    assert_eq!(issues(&host), [None, None, None, None]);
    assert!(book().started.is_empty(), "the plugin hears neither");
    drop(events);
    drop(host);
    let (host, _events) = disk.start(agent());
    assert_eq!(issues(&host), [None, None, None, None]);
}

#[test]
fn save_for_later_retries_a_rejected_project_action_into_one_ready_issue() {
    use heiko_ui::host::HostOut;
    use heiko_ui_plugin::points::{AtProject, ISSUES};
    use heiko_ui_state::{WorkspaceEvent, route::Route, update::HostUpdate};
    use serde_json::json;

    use crate::common::{
        host::{REPO, host_on},
        screen::{HostScreen, click_button, type_into},
    };

    let root = tempfile::tempdir().unwrap();
    let (host, events) = host_on(ScriptedModel::new(), root.path());
    let project = host.project_of(REPO).expect("test project");
    let mut ui = HostScreen::new(host, events, Route::NewRun);
    ui.screen.state_mut().take_workspace_events();

    const DRAFT: &str = "Collect invoice figures";
    let issues = |screen: &heiko_ui_rune::RuneScreenRunner| {
        heiko_ui_rune::plugins::contributions_by(
            screen.state(),
            ISSUES,
            &AtProject {
                project: project.clone(),
            },
        )
        .into_iter()
        .flat_map(|(_, book)| book.issues)
        .filter(|issue| issue.title == DRAFT)
        .collect::<Vec<_>>()
    };

    type_into(&mut ui.screen, "composer-input", DRAFT);
    ui.screen.state_mut().take_workspace_events();
    let catalog = ui.host.catalog_now();
    let mut missing_issues = catalog.clone();
    missing_issues
        .project_mut(&project)
        .unwrap()
        .plugins
        .remove(heiko_luau_plugins::NAME);
    ui.screen
        .state_mut()
        .apply_host_update(&HostUpdate::catalog(missing_issues), 1);
    ui.screen.invalidate();
    click_button(&mut ui.screen, "Save for later");
    assert!(ui.screen.state_mut().take_workspace_events().is_empty());
    assert_eq!(ui.screen.state().composer_text(), DRAFT);

    ui.screen
        .state_mut()
        .apply_host_update(&HostUpdate::catalog(catalog), 1);
    ui.screen.invalidate();
    click_button(&mut ui.screen, "Save for later");
    let mut outgoing = ui.screen.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::PluginAct {
            plugin,
            action,
            request: Some(request),
            ..
        },
    ] = outgoing.as_mut_slice()
    else {
        panic!("expected one tracked issue save");
    };
    assert_eq!(plugin, heiko_luau_plugins::NAME);
    assert_eq!(action["plugin"], heiko_luau_plugins::names::ISSUES);
    assert_eq!(action["project"], project.0);
    assert_eq!(action["args"]["text"], DRAFT);
    let request = request.clone();
    // Simulate the contributed plugin going inactive between the click and
    // host dispatch, using the same project-action handler and request ID.
    action["plugin"] = json!("inactive-issue-plugin");
    ui.send(outgoing);
    ui.wait_for(|screen, out| match out {
        HostOut::Update(HostUpdate::PluginActionFinished {
            request: id,
            error: Some(error),
            ..
        }) if id == &request => {
            assert!(error.contains("inactive-issue-plugin is not active"));
            assert_eq!(screen.state().composer_text(), DRAFT);
            assert!(issues(screen).is_empty());
            Some(())
        }
        _ => None,
    });

    click_button(&mut ui.screen, "Retry save");
    ui.wait_for(|screen, out| match out {
        HostOut::Update(HostUpdate::PluginActionFinished {
            request: id,
            error: None,
            ..
        }) => {
            assert_ne!(id, &request);
            assert!(screen.state().composer_text().is_empty());
            Some(())
        }
        _ => None,
    });
    let catalog = HostUpdate::catalog(ui.host.catalog_now());
    ui.screen.state_mut().apply_host_update(&catalog, 1);
    let created = issues(&ui.screen);
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].column, "ready");
}
