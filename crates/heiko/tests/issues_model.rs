//! Check local issue association after starts, edits, messages and restarts.
//! An unassigned session can open or join an issue mid-turn. The store,
//! host and UI must agree on that association after every generated step.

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
use heiko_testing::scripted::ScriptedModel;
use heiko_ui::host::Host;
use heiko_ui_plugin::{
    HostHalf,
    IssueLink,
    Manifest,
    OwnerId,
    PluginInfo,
    RunCtx,
    ScopedHostCx,
    UiPlugin,
    agents::{
        AgentId,
        work::{
            Brief,
            Eligibility,
            IssueId,
            Request,
            Tracker as IssueTracker,
            Update,
            WorkIssue,
        },
    },
    points::IssueHead,
    registry::HostFuture,
};
use heiko_ui_state::models::ModelChoice;
use heiko_vcs::Checkout;

use crate::common::host::{
    REPO,
    WAIT,
    checkout_with_readme,
    host_in,
    jj_repo,
    runtime,
};

const NAME: &str = "tracker";

/// Notifications record an explicit issue. A plugin cannot choose
/// a different issue in its reply or make one by hearing a read.
#[derive(Debug, Clone)]
struct Heard {
    owner: OwnerId,
    run: RunId,
}

#[derive(Debug, Default)]
struct Book {
    available: std::collections::BTreeSet<String>,
    made: u32,
    started: Vec<Heard>,
    issues: BTreeMap<RunId, String>,
}

static BOOK: Mutex<Book> = Mutex::new(Book {
    available: std::collections::BTreeSet::new(),
    made: 0,
    started: Vec::new(),
    issues: BTreeMap::new(),
});

/// The tool that opens the run's issue, as the agent calls it once its
/// work turns to changing code: a new one, or the one `id` names.
struct OpenIssue(IssueLink);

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
        self.0.attach(id.clone().try_into()?)?;
        Ok(ToolOutput::text(format!("opened {id}")))
    }
}

/// What the tracker adds to every run: the tool that opens its issue.
struct OpenIssues(IssueLink);

#[async_trait::async_trait]
impl heiko_agent::plugin::Plugin for OpenIssues {
    fn name(&self) -> &str {
        NAME
    }
    fn tools(&self) -> Vec<Arc<dyn AgentTool>> {
        vec![Arc::new(OpenIssue(self.0.clone()))]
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
    type Settings = ();

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        // Its tool that opens a run's issue.
        heiko_ui_plugin::Declaration::new()
            .seams(&[heiko_ui_plugin::Seam::Tools])
            .services(&[heiko_ui_plugin::services::names::ISSUE_LINK])
            .provides(&[heiko_ui_plugin::services::names::ISSUE_TRACKER])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
    }
}

struct TrackerHost;

impl IssueTracker for TrackerHost {
    fn record<'a>(
        &'a self,
        owner: &'a OwnerId,
        update: Update,
    ) -> HostFuture<'a, anyhow::Result<bool>> {
        Box::pin(async move {
            let Update::Assigned { run, issue } = update else {
                unreachable!("no publications in this model")
            };
            let mut book = book();
            if let Some(before) =
                book.issues.insert(run.clone(), issue.clone().into())
            {
                assert_eq!(
                    before,
                    issue.as_str(),
                    "a replay keeps its original assignment"
                );
            }
            book.started.push(Heard { owner: *owner, run });
            Ok(true)
        })
    }

    fn work_issue<'a>(
        &'a self,
        _: &'a OwnerId,
        id: &'a IssueId,
    ) -> HostFuture<'a, anyhow::Result<Option<WorkIssue>>> {
        Box::pin(async move {
            Ok(book().available.contains(id.as_str()).then(|| WorkIssue {
                id: id.clone(),
                brief: serde_json::from_value(serde_json::json!({"title":id}))
                    .unwrap(),
                eligibility: Eligibility::Ready,
            }))
        })
    }

    fn lookup<'a>(
        &'a self,
        _: &'a OwnerId,
        _: &'a IssueId,
    ) -> HostFuture<'a, anyhow::Result<Option<IssueHead>>> {
        unreachable!("admission should never read the board")
    }

    fn file<'a>(
        &'a self,
        _: AgentId,
        _: &'a Request,
        _: &'a Brief,
    ) -> HostFuture<'a, anyhow::Result<IssueId>> {
        unreachable!("no handoffs in this model")
    }
}

impl HostHalf for TrackerHost {
    fn provide(&self, _: &(), services: &mut heiko_ui_plugin::Provide<'_>) {
        services.offer(
            heiko_ui_plugin::services::names::ISSUE_TRACKER,
            Arc::new(TrackerHost) as Arc<dyn IssueTracker>,
        );
    }

    type Plugin = Tracker;
    type Host = ();

    async fn agent_plugins(
        &self,
        _: &(),
        run: &RunCtx,
        _: &(),
    ) -> anyhow::Result<Vec<Box<dyn heiko_agent::plugin::Plugin>>> {
        Ok(match run.services.get::<IssueLink>() {
            Some(link) => vec![Box::new(OpenIssues(link.clone()))],
            None => Vec::new(),
        })
    }

    async fn catalog(&self, _: &(), _: &ScopedHostCx, _: &()) -> PluginInfo {
        PluginInfo::default()
    }
}

/// The app's plugins and the tracker: a process has one registry.
fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        heiko_ui_state::plugins::install(
            heiko::plugins().with_host(Tracker, TrackerHost),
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

    /// A host started on what is on disk, as heiko starts, on `agent`.
    fn start(&self, agent: Agent) -> (Host, heiko_ui::host::HostWiring) {
        install();
        let rt = runtime();
        let store = rt.block_on(heiko_store_sqlite::open(self.db())).unwrap();
        let root = self.dir.path();
        // The tracker alone keeps issues here: the Luau plugin that does
        // is off, with those shipped off.
        let mut off = rt
            .block_on(heiko_luau_plugins::built_in::default_disabled())
            .unwrap();
        off.insert(heiko_luau_plugins::names::ISSUES.to_owned());
        let disabled = root
            .join("plugins")
            .join(heiko_luau_plugins::NAME)
            .join("disabled.json");
        std::fs::create_dir_all(disabled.parent().unwrap()).unwrap();
        std::fs::write(disabled, serde_json::to_string(&off).unwrap()).unwrap();
        let (host, events) = host_in(root, rt, store, agent);
        (
            host.with_repository(REPO, jj_repo(self.checkout.clone()))
                .unwrap(),
            events,
        )
    }
}

/// Waits for `run`'s turn to end.
fn wait_until_done(
    host: &Host,
    events: &mut heiko_ui::host::HostWiring,
    run: &RunId,
) {
    let deadline = Instant::now() + WAIT;
    let mut ended = false;
    while !ended || host.is_running(run) {
        assert!(Instant::now() < deadline, "{} did not end", run.0);
        match crate::common::host::try_run_event(events) {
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
    events: Option<heiko_ui::host::HostWiring>,
    /// The main chat: never an issue, never heard.
    main: Known,
    chats: Vec<Known>,
    said: u32,
}

impl Hosts {
    fn new() -> Self {
        *book() = Book::default();
        let disk = Disk::new();
        let llm = ScriptedModel::new();
        let (host, events) = disk.start(Agent::new(llm.clone()).name("coder"));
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
    fn write_to_main(&mut self, who: Writer, text: &str) {
        let heard = book().started.len();
        self.said += 1;
        let file = format!("main-{}.txt", self.said);
        let write = serde_json::json!({ "path": file, "content": "x\n" });
        let commit = crate::common::vcs_commit(&format!("feat: {file}"));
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
        assert_eq!(book().started.len(), heard, "no plugin hears it");
    }

    /// The person writes to the main chat.
    fn say_to_main(&mut self) {
        let text = self.words();
        self.write_to_main(Writer::Person, &text);
    }

    /// A new run, on `given` or on none. With `opens`, its agent opens
    /// its issue in its first step, a new one or the one named: only a
    /// run started on none does.
    fn start_run(
        &mut self,
        given: Option<String>,
        opens: Option<Option<String>>,
    ) {
        assert!(opens.is_none() || given.is_none());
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
        if let Some(id) = &given {
            book().available.insert(id.clone());
        }
        let view = host
            .block_on(host.start_on(
                text.as_str(),
                &ModelChoice::default(),
                REPO,
                given.clone().map(|id| id.try_into().unwrap()),
            ))
            .unwrap();
        self.wait(&view.id);
        assert_eq!(view.issue, given, "the first view agrees with the request");
        let heard = usize::from(given.is_some());
        let started = given;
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
            heard,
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
        let host = self.host();
        host.block_on(host.resume(
            &known.id,
            text.as_str(),
            &ModelChoice::default(),
        ))
        .unwrap();
        self.wait(&known.id);
        // A replay can repair an explicit assignment lost before the
        // first hook ran. Reading an unassigned session sends nothing.
        self.chats[at].heard += usize::from(known.issue.is_some());
        assert_eq!(
            book().started.len(),
            heard + usize::from(known.issue.is_some())
        );
        if known.issue.is_none() && opens.is_some() {
            self.chats[at].issue = Some(
                book()
                    .issues
                    .get(&known.id)
                    .expect("its agent opened its issue")
                    .clone(),
            );
        }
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
            let view = history
                .iter()
                .find(|view| &view.id == id)
                .unwrap_or_else(|| panic!("{} is not in history", id.0));
            assert_eq!(view.issue, known.issue, "{}'s issue, stored", id.0);
            assert_eq!(view.info().issue, known.issue);
            assert_eq!(
                book.issues.get(id),
                known.issue.as_ref(),
                "tracker disagrees"
            );
            let heard: Vec<&Heard> = book
                .started
                .iter()
                .filter(|heard| &heard.run == id)
                .collect();
            assert_eq!(heard.len(), known.heard, "{}: {heard:?}", id.0);
            for heard in heard {
                assert_eq!(heard.owner, view.owner, "in its owner");
            }
        }
        assert_eq!(self.main.issue, None, "the main chat has no issue");
        assert_eq!(
            book.started.len(),
            self.main.heard
                + self.chats.iter().map(|chat| chat.heard).sum::<usize>(),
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
#[hegel::state_machine]
impl Hosts {
    #[rule(weight = 3)]
    fn someone_writes_to_main(&mut self, tc: TestCase) {
        let who = tc.draw(gs::sampled_from(vec![
            Writer::Person,
            Writer::Person,
            Writer::Heiko,
        ]));
        let text = self.words();
        self.write_to_main(who, &text);
    }

    #[rule(weight = 4)]
    fn a_run_starts(&mut self, tc: TestCase) {
        let given = self.draw_issue(&tc);
        let opens = match given {
            None if tc.draw(gs::booleans()) => Some(self.draw_issue(&tc)),
            _ => None,
        };
        self.start_run(given, opens);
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

/// An explicit assignment survives an application restart.
#[test]
fn runs_name_their_issues_across_a_restart() {
    let mut hosts = Hosts::new();
    hosts.check();
    hosts.say_to_main();
    hosts.say_to_main();
    assert_eq!((hosts.main.issue.clone(), book().started.len()), (None, 0));
    hosts.start_run(None, None);
    hosts.start_run(Some("is-1".into()), None);
    hosts.start_run(Some("is-elsewhere".into()), None);
    hosts.start_run(None, None);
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
    hosts.say_to_main();
    hosts.start_run(None, None);
    assert_eq!(hosts.chats.last().unwrap().issue, None);
    hosts.check();
    assert_eq!(book().started.len(), 2);
}

/// The person's case: a run that only reads makes no issue, however
/// long it goes on; once its work turns to changing code its agent
/// opens one, and from that step the run works on it, in the host, in
/// history and after a restart. One that opens its issue in its first
/// step has it as that step ends, and one joins an issue there is.
#[test]
fn a_run_that_only_reads_makes_no_issue_then_opens_one_as_it_edits() {
    let mut hosts = Hosts::new();
    hosts.start_run(None, None);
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
    hosts.start_run(None, Some(None));
    assert_eq!(hosts.chats[1].issue.as_deref(), Some("is-2"));
    hosts.start_run(None, Some(Some("is-1".into())));
    assert_eq!(hosts.chats[2].issue.as_deref(), Some("is-1"));
    hosts.check();
    hosts.restart();
    hosts.check();
}

/// The case the person found: their first message in the workspace's main
/// chat made it an issue, titled with the message. The main chat is a
/// conversation: no plugin hears of it, and it has no issue, now, in
/// history, at heiko's own message, or after a restart.
#[test]
fn the_first_message_in_the_main_chat_makes_no_issue() {
    let mut hosts = Hosts::new();
    hosts.write_to_main(
        Writer::Person,
        "Hey, I want you to do an audit of the last 24h of changes.",
    );
    assert!(book().started.is_empty(), "{:?}", book().started);
    hosts.check();
    hosts.write_to_main(Writer::Heiko, "The check finished.");
    hosts.check();
    hosts.restart();
    hosts.write_to_main(Writer::Person, "And the day before?");
    hosts.check();
    assert!(book().started.is_empty());
}

/// Reads and restarts leave unassigned sessions alone.
#[test]
fn only_explicit_assignments_notify_the_tracker() {
    let mut hosts = Hosts::new();
    hosts.say_to_main();
    hosts.start_run(None, None);
    hosts.start_run(Some("is-7a20".into()), None);
    hosts.start_run(None, None);
    let issues: Vec<Option<&str>> = hosts
        .chats
        .iter()
        .map(|chat| chat.issue.as_deref())
        .collect();
    assert_eq!(issues, [None, Some("is-7a20"), None]);
    assert_eq!(book().started.len(), 1);
    hosts.check();
    hosts.restart();
    hosts.check();
    hosts.say_to_main();
    assert_eq!(hosts.main.issue, None);
    hosts.check();
}

#[test]
fn save_for_later_retries_a_rejected_action_on_the_personal_tracker() {
    use heiko_ui::host::HostOut;
    use heiko_ui_plugin::points::ISSUES;
    use heiko_ui_state::{
        HostCommand,
        WorkspaceEvent,
        route::Route,
        update::HostUpdate,
    };
    use serde_json::json;

    use crate::common::{
        host::host_on,
        screen::{HostScreen, click_button, type_into},
    };

    let root = tempfile::tempdir().unwrap();
    let (host, events) = host_on(ScriptedModel::new(), root.path());
    let owner = heiko_ui_plugin::OwnerId::Personal;
    let mut ui = HostScreen::new(host, events, Route::NewRun);
    ui.screen.state_mut().take_workspace_events();

    const DRAFT: &str = "Collect invoice figures";
    let issues = |screen: &heiko_ui_rune::RuneScreenRunner| {
        heiko_ui_rune::plugins::contributions_by(screen.state(), ISSUES, &owner)
            .into_iter()
            .flat_map(|(_, book)| book.issues)
            .filter(|issue| issue.title == DRAFT)
            .collect::<Vec<_>>()
    };

    type_into(&mut ui.screen, "composer-input", DRAFT);
    ui.screen.state_mut().take_workspace_events();
    let catalog = ui.host.catalog_now();
    let mut missing_issues = catalog.clone();
    let personal = &mut missing_issues.owners.as_mut().unwrap().personal;
    assert!(
        std::sync::Arc::make_mut(&mut personal.data)
            .0
            .remove(heiko_luau_plugins::names::ISSUES)
            .is_some()
    );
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
        WorkspaceEvent::Command(HostCommand::PluginAct {
            plugin,
            action,
            request: Some(request),
            ..
        }),
    ] = outgoing.as_mut_slice()
    else {
        panic!("expected one tracked issue save");
    };
    assert_eq!(plugin, heiko_luau_plugins::NAME);
    assert_eq!(action["plugin"], heiko_luau_plugins::names::ISSUES);
    assert_eq!(action["scope"], json!({"owner":owner}));
    assert_eq!(action["args"]["text"], DRAFT);
    let request = *request;
    // Simulate the contributed plugin going inactive between the click and
    // host dispatch, using the same owner and handler and request ID.
    action["plugin"] = json!("inactive-issue-plugin");
    ui.send(outgoing);
    ui.wait_for(|screen, out| match out {
        HostOut::Update(HostUpdate::PluginActionFinished(
            heiko_ui_plugin::client_surface::PluginActionFinished {
                request: id,
                error: Some(error),
                ..
            },
        )) if id == &request => {
            assert!(error.contains("inactive-issue-plugin is not active"));
            assert_eq!(screen.state().composer_text(), DRAFT);
            assert!(issues(screen).is_empty());
            Some(())
        }
        _ => None,
    });

    click_button(&mut ui.screen, "Retry save");
    ui.wait_for(|screen, out| match out {
        HostOut::Update(HostUpdate::PluginActionFinished(
            heiko_ui_plugin::client_surface::PluginActionFinished {
                request: id,
                error: None,
                ..
            },
        )) => {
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
