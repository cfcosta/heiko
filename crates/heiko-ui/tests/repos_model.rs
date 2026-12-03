//! Runs that work in several repositories of their project (ADR 0075),
//! against a plain model of them: each chat's home, the repositories it
//! was allowed into, what it asks for now, the files it committed in
//! each, and where it landed.
//!
//! The host is the real one, on a directory that outlives it, with a
//! forge that serves clones from a folder. One project holds three
//! repositories and a fourth is a project of its own. The model answers
//! what a message tells it: `«write p»` writes and commits `p`, in the
//! repository `@name/` names when it has one, and `«enter name»` asks
//! to work in `name`. The rules are what the person does: start a chat,
//! have it ask to enter a repository, allow or refuse that, have it
//! work in a repository (one it may not work in too), land it in one
//! repository or in all, drop it, and close heiko and start it again.
//!
//! What every case must show, after every step:
//! - a chat's repositories are distinct, all of its project, its home
//!   first, and its home never leaves;
//! - a file is written only in a repository the chat was allowed into:
//!   a path into another is refused, and leaves nothing there;
//! - a refused ask adds nothing, and an ask for a repository outside
//!   the project, or one the chat works in, never waits;
//! - landing in one repository moves that repository's trunk alone,
//!   and the chat ends for good once it landed in each;
//! - a restart changes none of it: the same repositories, the same
//!   workspaces, and the chat still works in each.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use futures_util::{FutureExt as _, future::BoxFuture};
use hegel::{HealthCheck, TestCase, generators as gs};
use heiko_agent::tool::RunId;
use heiko_ai::{
    llm::{EventStream, Llm, LlmError, LlmSession},
    message::{Message, Timestamp},
    responses::request::Settings,
};
use heiko_testing::{git::git, scripted::ScriptedModel};
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostConfig},
};
use heiko_ui_plugin::{ProjectId, RepoId};
use heiko_ui_remote::{
    models::ModelChoice,
    view::Ending,
    workspace::AddTo,
};
use heiko_vcs_host::{Identity, JjEnv};
use serde_json::json;

use crate::common::{LuauSettings as _, checkout, forge::FakeForge};

/// The repositories of the project the chats work in.
const WORK: [&str; 3] = ["lib0", "lib1", "lib2"];
/// A repository in a project of its own: no chat of the others' enters
/// it.
const ALONE: &str = "lib3";
/// How long a turn may take.
const WAIT: Duration = Duration::from_secs(60);

/// The marker `«verb arg»` in `text`.
fn marker(text: &str) -> Option<(&str, &str)> {
    let start = text.find('«')? + '«'.len_utf8();
    let end = start + text[start..].find('»')?;
    text[start..end].split_once(' ')
}

/// The repository a path names with `@name/`, if it names one.
fn named(path: &str) -> Option<&str> {
    path.strip_prefix('@')?.split_once('/').map(|(name, _)| name)
}

/// What the model answers, read from the turn's message.
#[derive(Debug, Clone, PartialEq)]
enum Reply {
    Text,
    Write(String),
    Commit(Option<String>, String),
    Enter(String),
}

/// The reply to `transcript`, by the message its turn started with and
/// how many replies the turn has had.
fn reply(transcript: &[Message]) -> Reply {
    let Some(at) = transcript
        .iter()
        .rposition(|message| matches!(message, Message::User(_)))
    else {
        return Reply::Text;
    };
    let Message::User(user) = &transcript[at] else {
        unreachable!()
    };
    let text = user.content.text();
    let step = transcript[at..]
        .iter()
        .filter(|message| matches!(message, Message::Assistant(_)))
        .count();
    match (marker(&text), step) {
        (Some(("write", path)), 0) => Reply::Write(path.to_owned()),
        (Some(("write", path)), 1) => {
            Reply::Commit(named(path).map(str::to_owned), path.to_owned())
        }
        (Some(("enter", name)), 0) => Reply::Enter(name.to_owned()),
        _ => Reply::Text,
    }
}

/// A model that answers every request as [`reply`] says.
#[derive(Clone, Default)]
struct Coder {
    model: ScriptedModel,
    /// Held from scripting a turn to drawing it, so a session draws its
    /// own.
    drawing: Arc<Mutex<()>>,
}

impl Llm for Coder {
    fn open(
        &self,
        settings: Settings,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        // A plugin's side request, such as a title, has no tools.
        let side = settings.tools.is_empty();
        let (coder, open) = (self.clone(), self.model.open(settings));
        async move {
            let inner = open.await?;
            Ok(Box::new(Session { coder, inner, side }) as Box<dyn LlmSession>)
        }
        .boxed()
    }
}

struct Session {
    coder: Coder,
    inner: Box<dyn LlmSession>,
    side: bool,
}

impl LlmSession for Session {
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
        let reply = match self.side {
            true => Reply::Text,
            false => reply(transcript),
        };
        let _drawing = self.coder.drawing.lock().unwrap();
        let _ = self.coder.model.clone().turn(|turn| match reply {
            Reply::Text => turn.text("Done."),
            Reply::Write(path) => turn.tool_call(
                "write",
                json!({ "path": path, "content": format!("{path}\n") }),
            ),
            Reply::Commit(None, path) => turn.tool_call(
                "vcs_commit",
                json!({ "message": format!("feat: {path}") }),
            ),
            Reply::Commit(Some(repo), path) => turn.tool_call(
                "vcs_commit",
                json!({
                    "message": format!("feat: {path}"),
                    "repository": repo,
                }),
            ),
            Reply::Enter(name) => turn.tool_call(
                "enter_repository",
                json!({
                    "repository": name,
                    "reason": format!("Work in {name} too?"),
                }),
            ),
        });
        self.inner.respond(transcript, timestamp)
    }
}

/// What outlives the host: heiko's directory and what the forge serves.
struct Disk {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

/// A repository with one commit at `dir`.
fn commit_in(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "--quiet"]);
    std::fs::write(dir.join("README.md"), "hello\n").unwrap();
    git(dir, &["add", "README.md"]);
    git(dir, &["commit", "--quiet", "-m", "first"]);
}

impl Disk {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        for name in WORK.iter().chain([&ALONE]) {
            commit_in(&root.join("forge/acme").join(format!("{name}.git")));
        }
        for dir in ["home", "config/jj"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        Self { _dir: dir, root }
    }

    /// heiko's identity under a config directory and a home of its own,
    /// both empty: none of the person's.
    fn identity(&self) -> Identity {
        let config = self.root.join("config");
        Identity {
            env: JjEnv {
                config_dir: Some(config.clone()),
                home_dir: Some(self.root.join("home")),
                vars: [(
                    "XDG_CONFIG_HOME".to_owned(),
                    config.display().to_string(),
                )]
                .into(),
                ..JjEnv::default()
            },
            ..Identity::default()
        }
    }

    /// A host started on what is on disk, as heiko starts.
    fn start(&self) -> Host {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let store = runtime
            .block_on(heiko_store_sqlite::open(self.root.join("runs.db")))
            .unwrap();
        let config = HostConfig {
            credentials: Credentials::new(self.root.join("config")),
            model: Some("gpt-6-luna".into()),
            store: self.root.join("runs.db"),
            repos: self.root.join("data/repos"),
            settings: self.root.join("models.json"),
            project_list: self.root.join("projects.json"),
            home: Some(self.root.join("home")),
            services: heiko_ui_plugin::Services::default().offer(
                heiko_ui_plugin::services::names::IDENTITY,
                self.identity(),
            ),
        };
        let agent =
            heiko_agent::agent::Agent::new(Coder::default()).name("coder");
        heiko::install();
        let (host, events) =
            Host::with_agent_no_jobs(runtime, agent, store, config);
        // Nothing reads the runs' events here: the host is asked.
        std::mem::forget(events);
        let web = format!("file://{}", self.root.join("forge").display());
        host.with_luau_settings(
            heiko_luau_plugins::names::MEMORY,
            json!({ "after_each_run": false }),
        )
        .with_forge(Arc::new(FakeForge::at(web).signed_in("cfcosta")))
        .with_listed_repos()
        .unwrap()
    }
}

/// How a chat stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    Open,
    Landed,
    Dropped,
}

/// A chat as the model has it.
#[derive(Debug, Clone)]
struct Chat {
    id: RunId,
    home: String,
    /// The name of its workspace: the same in each repository.
    workspace: String,
    /// The repositories it was allowed into, in order.
    entered: Vec<String>,
    /// The repository it asks for now, waiting.
    asking: Option<String>,
    /// The files it committed, by repository.
    files: BTreeMap<String, Vec<String>>,
    /// The repositories it landed in.
    landed: BTreeSet<String>,
    fate: Fate,
}

impl Chat {
    /// Every repository it works in, its home first.
    fn repos(&self) -> Vec<String> {
        std::iter::once(self.home.clone())
            .chain(self.entered.iter().cloned())
            .collect()
    }

    /// It can take a message: open, nothing landed, not waiting.
    fn takes_messages(&self) -> bool {
        self.fate == Fate::Open && self.landed.is_empty() && self.asking.is_none()
    }
}

struct Hosts {
    disk: Disk,
    /// The host, between two closings.
    host: Option<Host>,
    project: ProjectId,
    chats: Vec<Chat>,
    /// Counts the files written, so each has a name of its own.
    written: usize,
}

impl Hosts {
    fn new() -> Self {
        let disk = Disk::new();
        let host = disk.start();
        let clone = |name: &str, into: &AddTo| {
            host.block_on(
                host.clone_from_forge_into(&format!("acme/{name}"), into),
            )
            .unwrap()
        };
        clone(WORK[0], &AddTo::New("work".into()));
        let project = host.project_of(WORK[0]).unwrap();
        for name in &WORK[1..] {
            clone(name, &AddTo::Project(project.clone()));
        }
        clone(ALONE, &AddTo::Own);
        let hosts = Self {
            disk,
            host: Some(host),
            project,
            chats: Vec::new(),
            written: 0,
        };
        hosts.imported();
        hosts
    }

    fn host(&self) -> &Host {
        self.host.as_ref().expect("heiko is open")
    }

    /// Waits until every import ends.
    fn imported(&self) {
        let started = Instant::now();
        while self.host().is_importing() {
            assert!(started.elapsed() < WAIT, "an import never ends");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn id_of(&self, repo: &str) -> RepoId {
        self.host().repo(repo).expect("listed").id
    }

    fn name_of(&self, id: &RepoId) -> String {
        WORK.iter()
            .find(|name| &self.id_of(name) == id)
            .map(|name| (*name).to_owned())
            .expect("a repository of the project")
    }

    /// A file name no chat used.
    fn file(&mut self) -> String {
        self.written += 1;
        format!("f{}.txt", self.written)
    }

    /// Waits for `run`'s turn to end, or for it to ask and wait when
    /// `or_asks`. Whether it ended.
    fn wait(&self, run: &RunId, or_asks: bool) -> bool {
        let host = self.host();
        let deadline = Instant::now() + WAIT;
        loop {
            if !host.is_running(run) {
                return true;
            }
            if or_asks
                && host.repository_asks().iter().any(|ask| &ask.run == run)
            {
                return false;
            }
            assert!(Instant::now() < deadline, "{} did not stop", run.0);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Says `text` to the chat at `at`, and waits as [`Self::wait`].
    fn say(&self, at: usize, text: &str, or_asks: bool) -> bool {
        let host = self.host();
        let id = &self.chats[at].id;
        host.block_on(host.resume(id, text, &ModelChoice::default()))
            .unwrap_or_else(|error| {
                panic!("{} did not take {text:?}: {error:#}", id.0)
            });
        self.wait(id, or_asks)
    }

    /// Where the chat's workspace in `repo` is, or would be.
    fn workspace_in(&self, chat: &Chat, repo: &str) -> PathBuf {
        checkout(self.host(), repo).workspace_dir(&chat.workspace)
    }

    /// Whether `repo`'s trunk has the file `path`.
    fn on_trunk(&self, repo: &str, path: &str) -> bool {
        let checkout = checkout(self.host(), repo);
        let trunk = checkout.blocking().trunk().unwrap();
        checkout.blocking().file_at(&trunk, path).unwrap().is_some()
    }

    /// Every repository's trunk, by name.
    fn trunks(&self) -> BTreeMap<String, String> {
        WORK.iter()
            .chain([&ALONE])
            .map(|name| {
                let checkout = checkout(self.host(), name);
                ((*name).to_owned(), checkout.blocking().trunk().unwrap())
            })
            .collect()
    }

    fn start_chat(&mut self, home: &str) -> usize {
        let file = self.file();
        let host = self.host();
        let view = host
            .block_on(host.start(
                format!("«write {file}»").as_str(),
                &ModelChoice::default(),
                home,
            ))
            .unwrap_or_else(|error| panic!("no chat in {home}: {error:#}"));
        assert_eq!(view.repos, [self.id_of(home)], "a chat starts at home");
        assert_eq!(view.project, self.project);
        assert!(self.wait(&view.id, false));
        let host = self.host();
        let workspace = host
            .block_on(host.workspace(&view.id))
            .expect("it has a workspace")
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        self.chats.push(Chat {
            id: view.id,
            home: home.to_owned(),
            workspace,
            entered: Vec::new(),
            asking: None,
            files: BTreeMap::from([(home.to_owned(), vec![file])]),
            landed: BTreeSet::new(),
            fate: Fate::Open,
        });
        self.chats.len() - 1
    }

    /// The chat at `at` asks to enter `name`: it waits for the person
    /// when `name` is another repository of its project that it does
    /// not work in, and is told at once otherwise.
    fn ask(&mut self, at: usize, name: &str) {
        let chat = &self.chats[at];
        let waits = WORK.contains(&name)
            && name != chat.home
            && !chat.entered.iter().any(|entered| entered == name);
        let ended = self.say(at, &format!("«enter {name}»"), true);
        assert_eq!(!ended, waits, "{name}, asked by a chat of {}", chat.home);
        if waits {
            self.chats[at].asking = Some(name.to_owned());
        }
    }

    /// The person answers what the chat at `at` asks.
    fn answer(&mut self, at: usize, allow: bool) {
        let chat = self.chats[at].clone();
        let name = chat.asking.clone().expect("it asks");
        let before = self.workspace_in(&chat, &name).exists();
        let host = self.host();
        let entered = host
            .block_on(host.answer_repository_ask(&chat.id, allow))
            .unwrap_or_else(|error| panic!("{name} not entered: {error:#}"));
        assert!(self.wait(&chat.id, false), "the answered chat goes on");
        self.chats[at].asking = None;
        if allow {
            assert_eq!(entered, Some(self.id_of(&name)));
            self.chats[at].entered.push(name.clone());
            assert!(
                self.workspace_in(&chat, &name).is_dir(),
                "{name} has the chat's workspace"
            );
        } else {
            assert_eq!(entered, None);
            assert_eq!(
                self.workspace_in(&chat, &name).exists(),
                before,
                "a refused ask made a workspace in {name}"
            );
        }
        // An answer nobody waits for changes nothing.
        let host = self.host();
        assert_eq!(
            host.block_on(host.answer_repository_ask(&chat.id, true))
                .unwrap(),
            None
        );
    }

    /// The chat at `at` is told to write a file in `repo`: it does where
    /// it may work, and is refused elsewhere.
    fn work(&mut self, at: usize, repo: &str) {
        let file = self.file();
        let chat = self.chats[at].clone();
        let home = repo == chat.home;
        let allowed = home || chat.entered.iter().any(|name| name == repo);
        let path = if home {
            file.clone()
        } else {
            format!("@{repo}/{file}")
        };
        assert!(self.say(at, &format!("«write {path}»"), false));
        let written = self.workspace_in(&chat, repo).join(&file).is_file();
        // A repository outside the project is a mention of a file of
        // the home's, as any `@` path is.
        if WORK.contains(&repo) {
            assert_eq!(written, allowed, "{path}, by a chat of {}", chat.home);
        }
        if allowed {
            self.chats[at]
                .files
                .entry(repo.to_owned())
                .or_default()
                .push(file);
        } else {
            for name in WORK.iter().chain([&ALONE]) {
                let there = self.host().repo(name).unwrap().workspaces;
                let leaked = walk(&there).iter().any(|found| {
                    found.file_name().is_some_and(|name| *name == *file)
                        && !found.starts_with(self.workspace_in(&chat, &chat.home))
                });
                assert!(!leaked, "{file} was written in {name}");
            }
        }
    }

    /// Checks what landing the chat at `at` in `repos` did: each of
    /// their trunks has its files there, and no other trunk moved.
    fn landed(&mut self, at: usize, repos: &[String], before: &BTreeMap<String, String>) {
        let chat = self.chats[at].clone();
        for (name, trunk) in self.trunks() {
            if repos.contains(&name) {
                for file in chat.files.get(&name).into_iter().flatten() {
                    assert!(self.on_trunk(&name, file), "{file} on {name}");
                }
            } else {
                assert_eq!(trunk, before[&name], "{name}'s trunk moved");
            }
        }
        self.chats[at].landed.extend(repos.iter().cloned());
        let chat = &self.chats[at];
        let everywhere =
            chat.repos().iter().all(|repo| chat.landed.contains(repo));
        let host = self.host();
        let ending = host.block_on(host.ending_of(&chat.id)).unwrap();
        assert_eq!(
            matches!(ending, Some(Ending::Landed { .. })),
            everywhere,
            "{} landed in {:?} of {:?}",
            chat.id.0,
            chat.landed,
            chat.repos()
        );
        if everywhere {
            self.chats[at].fate = Fate::Landed;
        }
    }

    fn land_one(&mut self, at: usize, repo: &str) {
        let before = self.trunks();
        let id = self.chats[at].id.clone();
        let host = self.host();
        let report = host
            .block_on(host.queue_landing_in(&id, repo, None))
            .unwrap_or_else(|error| panic!("{repo} did not land: {error:#}"));
        assert!(
            report.landed.iter().any(|(run, _)| *run == id),
            "{} neither landed nor failed in {repo}: {:?}",
            id.0,
            report.failed
        );
        assert_eq!(
            report.elsewhere.contains(&id),
            repo != self.chats[at].home
        );
        self.landed(at, &[repo.to_owned()], &before);
        // It lands in a repository once.
        let host = self.host();
        assert!(
            host.block_on(host.queue_landing_in(&id, repo, None)).is_err()
                || self.chats[at].fate == Fate::Open
        );
    }

    fn land_all(&mut self, at: usize) {
        let before = self.trunks();
        let chat = self.chats[at].clone();
        let host = self.host();
        let reports = host.block_on(host.queue_landing_all(&chat.id)).unwrap();
        let waiting: Vec<String> = chat
            .repos()
            .into_iter()
            .filter(|repo| !chat.landed.contains(repo))
            .collect();
        let landed: Vec<String> = reports
            .iter()
            .map(|(target, report)| {
                let report = report.as_ref().unwrap_or_else(|error| {
                    panic!("{} did not land: {error:#}", target.name)
                });
                assert!(
                    report.landed.iter().any(|(run, _)| *run == chat.id),
                    "{:?}",
                    report.failed
                );
                target.name.clone()
            })
            .collect();
        assert_eq!(landed, waiting, "each repository left lands, once");
        self.landed(at, &landed, &before);
        assert_eq!(self.chats[at].fate, Fate::Landed);
    }

    fn drop_chat(&mut self, at: usize) {
        let before = self.trunks();
        let chat = self.chats[at].clone();
        let host = self.host();
        host.block_on(host.drop_child(&chat.id))
            .unwrap_or_else(|error| panic!("not dropped: {error:#}"));
        assert_eq!(self.trunks(), before, "a drop moved a trunk");
        let host = self.host();
        assert_eq!(
            host.block_on(host.ending_of(&chat.id)).unwrap(),
            Some(Ending::Dropped)
        );
        for repo in chat.repos() {
            if !chat.landed.contains(&repo) {
                assert!(
                    !self.workspace_in(&chat, &repo).join(".jj").exists(),
                    "{repo} keeps a dropped chat's workspace"
                );
            }
        }
        self.chats[at].fate = Fate::Dropped;
    }

    /// heiko closes and starts again on what it kept.
    fn restart(&mut self) {
        let dirs: Vec<Vec<PathBuf>> = self
            .chats
            .iter()
            .map(|chat| self.open_workspaces(chat))
            .collect();
        drop(self.host.take());
        self.host = Some(self.disk.start());
        self.imported();
        let host = self.host();
        host.block_on(host.recover()).unwrap();
        for (chat, dirs) in self.chats.iter().zip(dirs) {
            for dir in dirs {
                assert!(dir.is_dir(), "{} went with the restart", dir.display());
            }
            let _ = chat;
        }
    }

    /// The workspaces an open chat has: one in each repository it works
    /// in and has not landed in.
    fn open_workspaces(&self, chat: &Chat) -> Vec<PathBuf> {
        if chat.fate != Fate::Open {
            return Vec::new();
        }
        chat.repos()
            .iter()
            .filter(|repo| !chat.landed.contains(*repo))
            .map(|repo| self.workspace_in(chat, repo))
            .collect()
    }

    fn check(&self) {
        let host = self.host();
        let project: Vec<RepoId> =
            WORK.iter().map(|name| self.id_of(name)).collect();
        let history = host.block_on(host.history()).unwrap();
        for chat in &self.chats {
            let repos = host.block_on(host.repos_of(&chat.id)).unwrap();
            let expected: Vec<RepoId> =
                chat.repos().iter().map(|name| self.id_of(name)).collect();
            assert_eq!(repos, expected, "{}'s repositories", chat.id.0);
            assert_eq!(repos[0], self.id_of(&chat.home), "the home is first");
            let distinct: BTreeSet<&RepoId> = repos.iter().collect();
            assert_eq!(distinct.len(), repos.len(), "a repository twice");
            assert!(
                repos.iter().all(|repo| project.contains(repo)),
                "a repository outside the project"
            );
            // The store says the same to a view made from it.
            if let Some(view) = history.iter().find(|view| view.id == chat.id) {
                assert_eq!(view.repos, expected, "{}'s view", chat.id.0);
                assert_eq!(view.project, self.project);
            }
            for dir in self.open_workspaces(chat) {
                assert!(dir.is_dir(), "{} is gone", dir.display());
            }
            let fate = match host.block_on(host.ending_of(&chat.id)).unwrap() {
                None => Fate::Open,
                Some(Ending::Landed { .. }) => Fate::Landed,
                Some(Ending::Dropped) => Fate::Dropped,
            };
            assert_eq!(fate, chat.fate, "{}", chat.id.0);
        }
        let asking: BTreeSet<(RunId, String)> = host
            .repository_asks()
            .into_iter()
            .map(|ask| (ask.run, ask.repo))
            .collect();
        let expected: BTreeSet<(RunId, String)> = self
            .chats
            .iter()
            .filter_map(|chat| Some((chat.id.clone(), chat.asking.clone()?)))
            .collect();
        assert_eq!(asking, expected, "what waits for the person");
    }

    /// A chat that takes a message, when there is one.
    fn pick(&self, tc: &TestCase, fits: impl Fn(&Chat) -> bool) -> usize {
        let fitting: Vec<usize> = (0..self.chats.len())
            .filter(|at| fits(&self.chats[*at]))
            .collect();
        if fitting.is_empty() {
            tc.reject();
        }
        tc.draw(gs::sampled_from(fitting))
    }
}

/// Every file under `dir`.
fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.file_name().is_some_and(|name| name == ".jj" || name == ".git")
        {
            continue;
        }
        if path.is_dir() {
            found.extend(walk(&path));
        } else {
            found.push(path);
        }
    }
    found
}

#[hegel::state_machine]
impl Hosts {
    #[rule(weight = 3)]
    fn start_a_chat(&mut self, tc: TestCase) {
        if self.chats.len() >= 3 {
            tc.reject();
        }
        let home = tc.draw(gs::sampled_from(WORK.to_vec()));
        self.start_chat(home);
    }

    #[rule(weight = 4)]
    fn ask_to_enter(&mut self, tc: TestCase) {
        let at = self.pick(&tc, Chat::takes_messages);
        let mut names = WORK.to_vec();
        names.extend([ALONE, "nowhere"]);
        let name = tc.draw(gs::sampled_from(names));
        self.ask(at, name);
    }

    #[rule(weight = 4)]
    fn allow(&mut self, tc: TestCase) {
        let at = self.pick(&tc, |chat| chat.asking.is_some());
        self.answer(at, true);
    }

    #[rule(weight = 2)]
    fn refuse(&mut self, tc: TestCase) {
        let at = self.pick(&tc, |chat| chat.asking.is_some());
        self.answer(at, false);
    }

    #[rule(weight = 4)]
    fn work_in_a_repository(&mut self, tc: TestCase) {
        let at = self.pick(&tc, Chat::takes_messages);
        let mut names = WORK.to_vec();
        names.push(ALONE);
        let repo = tc.draw(gs::sampled_from(names));
        self.work(at, repo);
    }

    #[rule(weight = 3)]
    fn land_one_repository(&mut self, tc: TestCase) {
        let at = self.pick(&tc, |chat| {
            chat.fate == Fate::Open && chat.asking.is_none()
        });
        let chat = &self.chats[at];
        let waiting: Vec<String> = chat
            .repos()
            .into_iter()
            .filter(|repo| !chat.landed.contains(repo))
            .collect();
        let repo = tc.draw(gs::sampled_from(waiting));
        self.land_one(at, &repo);
    }

    #[rule(weight = 2)]
    fn land_everywhere(&mut self, tc: TestCase) {
        let at = self.pick(&tc, |chat| {
            chat.fate == Fate::Open && chat.asking.is_none()
        });
        self.land_all(at);
    }

    #[rule(weight = 1)]
    fn drop_a_chat(&mut self, tc: TestCase) {
        let at = self.pick(&tc, |chat| {
            chat.fate == Fate::Open && chat.asking.is_none()
        });
        self.drop_chat(at);
    }

    #[rule(weight = 2)]
    fn close_and_start_again(&mut self, tc: TestCase) {
        // A chat that waits for an answer is in its turn: heiko closing
        // would cut it off, which the crash model covers.
        if self.chats.iter().any(|chat| chat.asking.is_some()) {
            tc.reject();
        }
        self.restart();
    }

    #[invariant]
    fn the_host_has_what_the_model_does(&mut self, _tc: TestCase) {
        self.check();
    }
}

fn run(tc: TestCase, steps: i64) {
    let hosts = Hosts::new();
    hosts.check();
    hegel::stateful::machine(hosts).steps(steps).run(tc);
}

#[hegel::test(test_cases = 12, suppress_health_check = [HealthCheck::TooSlow])]
fn a_run_works_in_the_repositories_it_was_allowed_into(tc: TestCase) {
    run(tc, 14);
}

#[hegel::test(
    profile = "nightly_slow",
    suppress_health_check = [HealthCheck::TooSlow]
)]
#[ignore = "nightly"]
fn a_run_works_in_the_repositories_it_was_allowed_into_nightly(tc: TestCase) {
    run(tc, 30);
}

/// The whole of it once, by hand: a chat asks, is allowed, works in
/// both repositories, lands in one, then in the other, across a
/// restart.
#[test]
fn a_chat_lands_in_each_repository_it_worked_in() {
    let mut hosts = Hosts::new();
    let at = hosts.start_chat("lib0");
    hosts.ask(at, "lib1");
    hosts.check();
    hosts.answer(at, true);
    hosts.check();
    hosts.work(at, "lib1");
    hosts.work(at, "lib2");
    hosts.check();
    hosts.restart();
    hosts.check();
    hosts.work(at, "lib1");
    // What landing would do is worked out for each repository, with
    // the lines its files add there.
    let host = hosts.host();
    let forecasts = host
        .block_on(host.forecast_landings(&hosts.chats[at].id))
        .unwrap();
    let rows: Vec<(String, usize, usize, Option<usize>)> = forecasts
        .iter()
        .map(|row| {
            (
                hosts.name_of(&row.repo),
                row.added,
                row.removed,
                row.forecast.as_ref().map(|forecast| forecast.changes),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("lib0".to_owned(), 1, 0, Some(1)),
            ("lib1".to_owned(), 2, 0, Some(2)),
        ]
    );
    hosts.land_one(at, "lib1");
    hosts.check();
    hosts.restart();
    hosts.check();
    hosts.land_all(at);
    hosts.check();
}

/// A refused ask adds nothing, and the chat keeps to its home.
#[test]
fn a_refused_ask_adds_nothing() {
    let mut hosts = Hosts::new();
    let at = hosts.start_chat("lib1");
    hosts.ask(at, "lib0");
    hosts.answer(at, false);
    hosts.check();
    hosts.work(at, "lib0");
    hosts.ask(at, ALONE);
    hosts.ask(at, "lib1");
    hosts.check();
    hosts.land_all(at);
    hosts.check();
}
