//! A run that works in several repositories of its project (ADR 0075;
//! `docs/reference/vcs.md`, "Entered repositories"): it starts in one,
//! its home, and is let into others while it runs
//! (`RunWorkspace::enter`), each a checkout of its own. An agent with
//! the home's parts, as the host builds it, runs drawn turns that enter
//! repositories, write files in them and call `vcs_commit` with
//! `repository`; heiko may restart in the middle, and the run ends by
//! answering or failing.
//!
//! The model is, for each repository the run works in, a stack of
//! changes (a description and a file tree) with `@` on top. What it
//! holds to:
//! - each turn leaves one link per repository the run works in by the
//!   turn's end, the entered ones' with their id and the home's last,
//!   without one; each is a snapshot of `@` there, on its parent there;
//! - entering a repository again changes nothing;
//! - a `vcs_commit` commits in the repository it names, and one that
//!   names a repository the run has not entered changes nothing;
//! - a restart keeps every workspace's files, those not committed too;
//! - a run that answers with work left anywhere is held once, and what
//!   is left is committed in each repository apart; a failed run keeps
//!   it in `@`;
//! - the run's head in each checkout names its newest commit there, and
//!   a checkout the run never entered has no workspace and no head; no
//!   trunk moves;
//! - the turn observers hear the home's paths only.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use common::{Workspace, checkout, links};
use hegel::{TestCase, generators as gs};
use heiko_agent::{
    agent::{Agent, Checkpoint, Outcome},
    error::ToolError,
    plugin::Plugin,
    tool::{AgentTool, RunId, ToolCtx, ToolOutput, TypedTool},
};
use heiko_ai::message::{InputBlock, Message};
use heiko_testing::scripted::ScriptedModel;
use heiko_tools_host::{path::Root, plugin::CodingTools};
use heiko_ui_plugin::{
    RunKind,
    TurnHooks,
    registry::HostFuture,
    vcs::{
        self,
        ChildWorkspace,
        Link,
        Newest,
        Repository as _,
        RunSpec,
        WORKSPACE_PLUGIN,
    },
};
use heiko_vcs_host::{
    COMMIT_THERE,
    CheckoutRepo,
    Head,
    Identity,
    JjRepository,
    run_workspace::COMMIT_FIRST,
    tools::{not_entered, tool},
};
use schemars::JsonSchema;
use serde::Deserialize;

const ENTER_REPOSITORY: &str = "enter_repository";
use serde_json::json;

use crate::common;

/// The run's workspace, in every checkout it works in.
const RUN: &str = "run";
/// The repositories beside the home, as the project lists them, and
/// their ids.
const OTHERS: [(&str, &str); 2] = [("docs", "repo-docs"), ("lib", "repo-lib")];
const PATHS: [&str; 3] = ["a.txt", "b.txt", "dir/c.txt"];
const VALUES: [&str; 3] = ["", "one\n", "two\n"];

type Tree = BTreeMap<&'static str, &'static str>;

fn trunk_tree() -> Tree {
    Tree::from([("a.txt", "one\n")])
}

fn value(text: &[u8]) -> &'static str {
    VALUES
        .iter()
        .find(|v| v.as_bytes() == text)
        .unwrap_or_else(|| panic!("unexpected contents {text:?}"))
}

fn files(dir: &Path) -> Tree {
    PATHS
        .iter()
        .filter_map(|path| {
            let bytes = std::fs::read(dir.join(path)).ok()?;
            Some((*path, value(&bytes)))
        })
        .collect()
}

fn at_commit(checkout: &CheckoutRepo, commit: &str) -> Tree {
    PATHS
        .iter()
        .filter_map(|path| {
            let (bytes, _) = checkout.file_at(commit, path).unwrap()?;
            Some((*path, value(&bytes)))
        })
        .collect()
}

fn changed_paths(from: &Tree, to: &Tree) -> Vec<String> {
    PATHS
        .iter()
        .filter(|path| from.get(*path) != to.get(*path))
        .map(|path| (*path).to_owned())
        .collect()
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// A project's checkouts as one process has them: the home's first,
/// then [`OTHERS`]'.
struct Project {
    checkouts: Vec<CheckoutRepo>,
    repositories: Vec<JjRepository>,
}

impl Project {
    /// New checkouts under `root`, each with `a.txt`, `one`, on trunk.
    fn new(root: &Path) -> Self {
        Self::of(
            (0..=OTHERS.len())
                .map(|n| checkout(&root.join(n.to_string())))
                .collect(),
        )
    }

    /// The same checkouts opened again, as heiko does after a restart.
    fn reopened(root: &Path) -> Self {
        Self::of(
            (0..=OTHERS.len())
                .map(|n| {
                    let dir = root.join(n.to_string()).join("p");
                    CheckoutRepo::open(dir, Identity::default()).unwrap()
                })
                .collect(),
        )
    }

    fn of(checkouts: Vec<CheckoutRepo>) -> Self {
        let repositories = checkouts
            .iter()
            .map(|checkout| {
                JjRepository::new(checkout.clone().into(), Identity::default())
            })
            .collect();
        Self {
            checkouts,
            repositories,
        }
    }

    /// The run's workspace in the checkout `at`, not made yet.
    async fn workspace(&self, at: usize) -> Workspace {
        self.repositories[at]
            .run_workspace(RunSpec {
                name: RUN.into(),
                kind: RunKind::Chat,
            })
            .await
            .unwrap()
    }

    /// Lets `home` into the other repository `other`, as the host does.
    async fn enter(
        &self,
        home: &Workspace,
        other: usize,
    ) -> anyhow::Result<()> {
        let (name, id) = OTHERS[other];
        home.enter(id, name, self.workspace(other + 1).await).await
    }

    fn dir(&self, at: usize) -> PathBuf {
        self.checkouts[at].workspace_dir(RUN)
    }

    /// The agent on `home`, as the host builds a run, with the test's
    /// own `enter_repository` and `put`.
    fn agent(self: &Arc<Self>, llm: ScriptedModel, home: &Workspace) -> Agent {
        let agent = Agent::new(llm)
            .name("coder")
            .plugin(CodingTools::new(Root::new(home.dir())));
        home.agent_plugins()
            .into_iter()
            .fold(agent, Agent::boxed_plugin)
            .plugin(ProjectTools {
                project: self.clone(),
                home: home.clone(),
            })
    }
}

/// What the host adds for a project: the tool that lets the run into a
/// repository (the person always agrees), and one that writes a file in
/// a repository the run works in.
struct ProjectTools {
    project: Arc<Project>,
    home: Workspace,
}

#[async_trait]
impl Plugin for ProjectTools {
    fn name(&self) -> &str {
        "test-project"
    }

    fn tools(&self) -> Vec<Arc<dyn AgentTool>> {
        vec![
            tool(Enter {
                project: self.project.clone(),
                home: self.home.clone(),
            }),
            tool(Put {
                project: self.project.clone(),
            }),
        ]
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
struct EnterArgs {
    name: String,
}

struct Enter {
    project: Arc<Project>,
    home: Workspace,
}

#[async_trait]
impl TypedTool for Enter {
    type Args = EnterArgs;
    const NAME: &'static str = ENTER_REPOSITORY;
    const DESCRIPTION: &'static str = "Asks to work in a repository.";

    async fn call(
        &self,
        args: EnterArgs,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let other = OTHERS
            .iter()
            .position(|(name, _)| *name == args.name)
            .ok_or_else(|| ToolError::from("no such repository".to_owned()))?;
        self.project
            .enter(&self.home, other)
            .await
            .map_err(|error| ToolError::from(format!("{error:#}")))?;
        Ok(ToolOutput::text("entered"))
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
struct PutArgs {
    repository: Option<String>,
    path: String,
    content: String,
}

/// Writes a file in the run's workspace in a repository, which must be
/// there: the coding tools of a run in several repositories are the
/// host's.
struct Put {
    project: Arc<Project>,
}

#[async_trait]
impl TypedTool for Put {
    type Args = PutArgs;
    const NAME: &'static str = "put";
    const DESCRIPTION: &'static str = "Writes a file in a repository.";

    async fn call(
        &self,
        args: PutArgs,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let at = match &args.repository {
            None => 0,
            Some(name) => {
                1 + OTHERS
                    .iter()
                    .position(|(known, _)| known == name)
                    .ok_or_else(|| ToolError::from("no such".to_owned()))?
            }
        };
        let dir = self.project.dir(at);
        if !dir.exists() {
            return Err("not entered".to_owned().into());
        }
        let path = dir.join(&args.path);
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path, &args.content)?;
        Ok(ToolOutput::text("written"))
    }
}

/// What a turn's model does, in order. A repository is the home
/// (`None`) or one of [`OTHERS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Enter(usize),
    Write(Option<usize>, &'static str, &'static str),
    Commit(Option<usize>),
}
hegel::pretty_print_as_debug!(Action);

/// How the run ends after its drawn turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// The model answers; held once if any `@` has changes.
    Answer,
    /// The connection drops on the turn after them.
    Fail,
}
hegel::pretty_print_as_debug!(End);

/// heiko closing in the middle: the connection drops, a file may be
/// written while it is closed, and the run goes on with these turns.
#[derive(Debug, Clone)]
struct Restart {
    edit: Option<(Option<usize>, &'static str, &'static str)>,
    turns: Vec<Vec<Action>>,
}
hegel::pretty_print_as_debug!(Restart);

#[hegel::composite]
fn repository(tc: &TestCase) -> Option<usize> {
    match tc.draw(gs::integers::<usize>().max_value(OTHERS.len())) {
        0 => None,
        n => Some(n - 1),
    }
}

#[hegel::composite]
fn action(tc: &TestCase) -> Action {
    match tc.draw(gs::integers::<u8>().max_value(9)) {
        0..=2 => Action::Enter(
            tc.draw(gs::integers::<usize>().max_value(OTHERS.len() - 1)),
        ),
        3..=6 => Action::Write(
            tc.draw(repository()),
            tc.draw(gs::sampled_from(PATHS.to_vec())),
            tc.draw(gs::sampled_from(VALUES.to_vec())),
        ),
        _ => Action::Commit(tc.draw(repository())),
    }
}

#[hegel::composite]
fn turns(tc: &TestCase) -> Vec<Vec<Action>> {
    tc.draw(
        gs::vecs(gs::vecs(action()).max_size(4))
            .min_size(1)
            .max_size(3),
    )
}

/// One repository's changes above trunk, oldest first, and `@`.
#[derive(Debug, Clone)]
struct Repo {
    stack: Vec<(String, Tree)>,
    wc: Tree,
    /// `@` as the turn before left it, or as the workspace was made.
    last: Tree,
}

impl Repo {
    fn new() -> Self {
        Self {
            stack: Vec::new(),
            wc: trunk_tree(),
            last: trunk_tree(),
        }
    }

    fn parent(&self) -> Tree {
        self.stack
            .last()
            .map(|(_, tree)| tree.clone())
            .unwrap_or_else(trunk_tree)
    }

    fn dirty(&self) -> bool {
        self.wc != self.parent()
    }

    fn commit(&mut self, message: &str) {
        self.stack.push((message.to_owned(), self.wc.clone()));
    }
}

/// A link a turn is to leave.
#[derive(Debug, Clone)]
struct Linked {
    /// The entered repository, by its place in [`OTHERS`]; the home is
    /// `None`.
    repo: Option<usize>,
    wc: Tree,
    parent: Tree,
    changed: Vec<String>,
}

/// The run's repositories: its home, and those it entered, in order.
#[derive(Debug, Clone)]
struct Model {
    home: Repo,
    entered: Vec<(usize, Repo)>,
    commits: usize,
    /// Each turn's links, in the order they are stored.
    turns: Vec<Vec<Linked>>,
}

impl Model {
    fn new() -> Self {
        Self {
            home: Repo::new(),
            entered: Vec::new(),
            commits: 0,
            turns: Vec::new(),
        }
    }

    fn repo(&mut self, at: Option<usize>) -> Option<&mut Repo> {
        match at {
            None => Some(&mut self.home),
            Some(at) => self
                .entered
                .iter_mut()
                .find(|(known, _)| *known == at)
                .map(|(_, repo)| repo),
        }
    }

    /// Applies one action, and returns the tool call that makes it.
    fn apply(&mut self, action: Action) -> (&'static str, serde_json::Value) {
        let named = |at: Option<usize>| at.map(|at| OTHERS[at].0);
        match action {
            Action::Enter(at) => {
                if self.repo(Some(at)).is_none() {
                    self.entered.push((at, Repo::new()));
                }
                (ENTER_REPOSITORY, json!({ "name": OTHERS[at].0 }))
            }
            Action::Write(at, path, content) => {
                if let Some(repo) = self.repo(at) {
                    repo.wc.insert(path, content);
                }
                (
                    "put",
                    json!({
                        "repository": named(at),
                        "path": path,
                        "content": content,
                    }),
                )
            }
            Action::Commit(at) => {
                self.commits += 1;
                let message = format!("feat: commit {}", self.commits);
                if let Some(repo) = self.repo(at) {
                    repo.commit(&message);
                }
                let mut args = json!({ "message": message });
                if let Some(name) = named(at) {
                    args["repository"] = json!(name);
                }
                ("vcs_commit", args)
            }
        }
    }

    /// Ends a turn: one link per repository, the home's last.
    fn end_turn(&mut self) {
        let link = |repo: &mut Repo, at: Option<usize>| {
            let linked = Linked {
                repo: at,
                wc: repo.wc.clone(),
                parent: repo.parent(),
                changed: changed_paths(&repo.last, &repo.wc),
            };
            repo.last = repo.wc.clone();
            linked
        };
        let mut links: Vec<Linked> = self
            .entered
            .iter_mut()
            .map(|(at, repo)| link(repo, Some(*at)))
            .collect();
        links.push(link(&mut self.home, None));
        self.turns.push(links);
    }

    fn dirty(&self) -> bool {
        self.home.dirty() || self.entered.iter().any(|(_, repo)| repo.dirty())
    }
}

/// What is left in the repository `at` is committed with this.
fn leftover(at: Option<usize>) -> String {
    match at {
        None => "feat: left at home".to_owned(),
        Some(at) => format!("feat: left in {}", OTHERS[at].0),
    }
}

/// Scripts `turns` on `llm`, through the model.
fn script(
    model: &mut Model,
    mut llm: ScriptedModel,
    turns: &[Vec<Action>],
) -> ScriptedModel {
    for actions in turns {
        let calls: Vec<_> =
            actions.iter().map(|action| model.apply(*action)).collect();
        llm = llm.turn(move |mut t| {
            if calls.is_empty() {
                return t.tool_call("read", json!({ "path": "a.txt" }));
            }
            for (name, args) in calls {
                t = t.tool_call(name, args);
            }
            t
        });
        model.end_turn();
    }
    llm
}

/// The model tests, which run in the Nightly tier by this module's
/// name (`.config/nextest.toml`).
mod entered_repos_model {
    use super::*;

    /// The run's turns follow the model in every repository it works in,
    /// through a restart, to its end.
    #[hegel::test(
        test_cases = 60,
        suppress_health_check = [hegel::HealthCheck::TooSlow]
    )]
    fn a_run_in_several_repositories_follows_the_model(tc: TestCase) {
        let first = tc.draw(turns());
        let restart = tc.draw(gs::booleans()).then(|| Restart {
            edit: tc.draw(gs::booleans()).then(|| {
                (
                    tc.draw(repository()),
                    tc.draw(gs::sampled_from(PATHS.to_vec())),
                    tc.draw(gs::sampled_from(VALUES.to_vec())),
                )
            }),
            turns: tc.draw(turns()),
        });
        let end = tc.draw(gs::sampled_from(vec![End::Answer, End::Fail]));
        check(&tc, &first, restart.as_ref(), end);
    }
}

/// Runs the turns, the restart and the end through the real plugins,
/// and checks every repository against the model.
fn check(
    tc: &TestCase,
    first: &[Vec<Action>],
    restart: Option<&Restart>,
    end: End,
) {
    let mut model = Model::new();
    let mut llm = script(&mut model, ScriptedModel::new(), first);
    // What the model has as heiko closes, to make the edit on.
    let mut closed = None;
    if let Some(restart) = restart {
        llm = llm.turn(|t| t.dropped());
        model.end_turn();
        if let Some((at, path, content)) = restart.edit
            && let Some(repo) = model.repo(at)
        {
            repo.wc.insert(path, content);
            tc.event("a file is written while heiko is closed");
        }
        closed = Some(model.entered.iter().map(|(at, _)| *at).collect());
        llm = script(&mut model, llm, &restart.turns);
    }
    match end {
        End::Answer => {
            llm = llm.turn(|t| t.text("done"));
            model.end_turn();
            if model.dirty() {
                llm = llm.turn(|t| t.text("still done"));
                model.end_turn();
                if model.home.dirty() {
                    model.home.commit(&leftover(None));
                    llm = llm.turn(|t| t.text(leftover(None)));
                }
                for (at, repo) in &mut model.entered {
                    if repo.dirty() {
                        tc.event("work left in an entered repository");
                        repo.commit(&leftover(Some(*at)));
                        let message = leftover(Some(*at));
                        llm = llm.turn(move |t| t.text(message));
                    }
                }
            }
        }
        End::Fail => {
            llm = llm.turn(|t| t.dropped());
            model.end_turn();
        }
    }
    tc.event(match model.entered.len() {
        0 => "the run stays at home",
        1 => "the run enters one repository",
        _ => "the run enters two repositories",
    });

    let root = tempfile::tempdir().unwrap();
    let ran = run(root.path(), &llm, restart, closed);
    assert_eq!(llm.remaining(), 0, "the run stopped with {:?}", ran.stop);
    compare(&ran, &model, end);
}

/// What a run left, to check against the model.
struct Ran {
    project: Arc<Project>,
    run: RunId,
    stop: heiko_agent::event::StopReason,
    links: Vec<Link>,
    /// The paths the home's turn observers heard, a turn each.
    heard: Vec<Vec<String>>,
    /// Trunk in each checkout, before the run.
    trunks: Vec<String>,
}

/// Runs `llm`'s script from a new project under `root`. With `restart`,
/// the first process ends as the script's connection drops; a second
/// opens the checkouts again, enters the repositories in `closed` before
/// the run starts, and goes on with the run.
fn run(
    root: &Path,
    llm: &ScriptedModel,
    restart: Option<&Restart>,
    closed: Option<Vec<usize>>,
) -> Ran {
    runtime().block_on(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let heard: Arc<Mutex<Vec<Vec<String>>>> = Arc::default();
        let hear = |home: &Workspace| {
            let heard = heard.clone();
            home.turns().on_turn(move |turn| {
                heard.lock().unwrap().push(turn.paths.clone())
            });
        };
        let mut project = Arc::new(Project::new(root));
        let trunks: Vec<String> = project
            .checkouts
            .iter()
            .map(|checkout| checkout.trunk().unwrap())
            .collect();
        let home = project.workspace(0).await;
        hear(&home);
        let mut outcome: Outcome = project
            .agent(llm.clone(), &home)
            .run("work", &store)
            .await
            .unwrap();
        drop(home);
        if let Some(restart) = restart {
            project = Arc::new(Project::reopened(root));
            if let Some((at, path, content)) = restart.edit {
                let dir = project.dir(at.map_or(0, |at| at + 1));
                if dir.exists() {
                    let path = dir.join(path);
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(path, content).unwrap();
                }
            }
            let home = project.workspace(0).await;
            hear(&home);
            for other in closed.unwrap_or_default() {
                project.enter(&home, other).await.unwrap();
            }
            outcome = project
                .agent(llm.clone(), &home)
                .resume(&outcome.run)
                .run("go on", &store)
                .await
                .unwrap();
        }
        let entries = store
            .plugin_entries(&outcome.run.0, WORKSPACE_PLUGIN)
            .await
            .unwrap();
        let links: Vec<Link> =
            links(&entries).into_iter().map(|(_, link)| link).collect();
        assert_eq!(
            links.len(),
            entries.len(),
            "every record is a link: {entries:?}"
        );
        let heard = heard.lock().unwrap().clone();
        Ran {
            project,
            run: outcome.run,
            stop: outcome.stop,
            links,
            heard,
            trunks,
        }
    })
}

/// Checks what the run left against the model.
fn compare(ran: &Ran, model: &Model, end: End) {
    let Ran {
        project,
        run,
        links,
        heard,
        trunks,
        ..
    } = ran;
    // One link per repository a turn, the home's last.
    let want: Vec<&Linked> = model.turns.iter().flatten().collect();
    assert_eq!(links.len(), want.len(), "the run's links: {links:#?}");
    let mut at = 0;
    for (n, turn) in model.turns.iter().enumerate() {
        let number = links[at].turn;
        if n > 0 {
            assert!(links[at - 1].turn < number, "turn {n} has a new number");
        }
        for want in turn {
            let link = &links[at];
            at += 1;
            let id = want.repo.map(|other| OTHERS[other].1.to_owned());
            assert_eq!(link.repo, id, "turn {n}'s link is in its repository");
            assert_eq!(link.turn, number, "turn {n}'s links share its number");
            assert_eq!(link.workspace, RUN);
            assert!(link.snapshot && link.from.is_none());
            let checkout =
                &project.checkouts[want.repo.map_or(0, |other| other + 1)];
            assert_eq!(
                at_commit(checkout, &link.commit_id),
                want.wc,
                "turn {n}'s files in {id:?}"
            );
            let parent = checkout.parent_of(&link.commit_id).unwrap().unwrap();
            assert_eq!(
                at_commit(checkout, &parent),
                want.parent,
                "turn {n}'s parent in {id:?}"
            );
            assert_eq!(
                link.changed,
                !want.changed.is_empty(),
                "turn {n} changed {id:?}"
            );
        }
        assert_eq!(
            heard[n],
            turn.last().unwrap().changed,
            "turn {n}'s paths at home"
        );
    }
    assert_eq!(heard.len(), model.turns.len(), "one hearing a turn");

    // Each checkout: the run's stack and files where it works, nothing
    // of it where it does not, and trunk where it was.
    let head = Head::Run(run.clone());
    for (at, checkout) in project.checkouts.iter().enumerate() {
        let name = if at == 0 { "home" } else { OTHERS[at - 1].0 };
        assert_eq!(checkout.trunk().unwrap(), trunks[at], "{name}'s trunk");
        let repo = match at {
            0 => Some(&model.home),
            _ => model
                .entered
                .iter()
                .find(|(other, _)| other + 1 == at)
                .map(|(_, repo)| repo),
        };
        let Some(repo) = repo else {
            assert_eq!(checkout.workspaces().unwrap(), [""; 0], "{name}");
            assert_eq!(checkout.run_heads().unwrap(), [""; 0], "{name}");
            assert_eq!(checkout.head(&head).unwrap(), None, "{name}");
            continue;
        };
        assert_eq!(checkout.workspaces().unwrap(), [RUN], "{name}");
        assert_eq!(checkout.run_heads().unwrap().len(), 1, "{name}'s heads");
        let newest = checkout.head(&head).unwrap().expect("the run's head");
        let stack: Vec<(String, Tree)> = checkout
            .stack(&newest)
            .unwrap()
            .into_iter()
            .map(|change| {
                (
                    change.description.trim().to_owned(),
                    at_commit(checkout, &change.commit_id),
                )
            })
            .collect();
        assert_eq!(stack, repo.stack, "the run's stack in {name}");
        if repo.stack.is_empty() {
            assert_eq!(newest, trunks[at], "{name}");
        }
        assert_eq!(files(&project.dir(at)), repo.wc, "the files in {name}");
        // What the host reads to land the run there.
        let read = runtime()
            .block_on(project.repositories[at].newest(run, RUN))
            .unwrap();
        if repo.dirty() {
            assert_eq!(end, End::Fail, "an answer leaves nothing in {name}");
            assert_eq!(read, Newest::Uncommitted, "{name}");
        } else {
            assert_eq!(read, Newest::Commit(newest), "{name}");
        }
    }
}

/// What every tool result and user message the model read says, and
/// whether a result failed.
fn read_by(llm: &ScriptedModel) -> Vec<(String, bool)> {
    let mut read = Vec::new();
    for request in llm.requests() {
        for message in &request.transcript {
            let said = match message {
                Message::User(user) => (user.content.text(), false),
                Message::ToolResult(result) => {
                    let text = result
                        .content
                        .iter()
                        .filter_map(|block| match block {
                            InputBlock::Text(text) => Some(text.text.as_str()),
                            InputBlock::Image(_) => None,
                        })
                        .collect();
                    (text, result.is_error)
                }
                _ => continue,
            };
            if !read.contains(&said) {
                read.push(said);
            }
        }
    }
    read
}

/// A run enters `docs` and writes `b.txt` there and at home. A
/// `vcs_commit` with `repository` commits in `docs` and leaves the
/// home's file in `@`; the other tools read `docs` by the same name;
/// one that names `lib`, which the run does not have mounted, is
/// refused, and changes nothing. The run is then held for
/// the home's file alone.
#[test]
fn a_commit_with_a_repository_commits_there_and_not_at_home() {
    let root = tempfile::tempdir().unwrap();
    let put = |repository: Option<&str>| json!({ "repository": repository, "path": "b.txt", "content": "two\n" });
    let llm = ScriptedModel::new()
        .turn(|t| {
            t.tool_call(ENTER_REPOSITORY, json!({ "name": "docs" }))
                .tool_call("put", put(Some("docs")))
                .tool_call("put", put(None))
        })
        .turn(|t| {
            t.tool_call("vcs_status", json!({ "repository": "docs" }))
                .tool_call(
                    "vcs_commit",
                    json!({ "message": "docs: b", "repository": "docs" }),
                )
                .tool_call("vcs_log", json!({ "repository": "docs" }))
        })
        .turn(|t| {
            t.tool_call(
                "vcs_commit",
                json!({ "message": "feat: lib", "repository": "lib" }),
            )
            .tool_call("vcs_status", json!({ "repository": "lib" }))
        })
        .turn(|t| t.text("done"))
        .turn(|t| t.text("still done"))
        .turn(|t| t.text("feat: b at home"));
    let ran = run(root.path(), &llm, None, None);
    assert_eq!(llm.remaining(), 0, "{:?}", ran.stop);
    let read = read_by(&llm);
    let has = |text: &str, failed: bool| {
        read.iter()
            .any(|(said, error)| said.contains(text) && *error == failed)
    };
    assert_eq!(
        not_entered("lib"),
        "This run does not have a repository named `lib` mounted in its \
         project."
    );
    let refused = read
        .iter()
        .filter(|(said, failed)| *failed && said.contains(&not_entered("lib")))
        .count();
    assert_eq!(refused, 1, "both calls are refused the same way: {read:#?}");
    assert!(has("A b.txt", false), "docs' status: {read:#?}");
    assert!(has("docs: b", false), "docs' log: {read:#?}");
    assert!(
        has(&format!("{COMMIT_FIRST} Uncommitted: b.txt."), false),
        "{read:#?}"
    );
    assert!(!has(COMMIT_THERE, false), "{read:#?}");

    let head = Head::Run(ran.run.clone());
    let [home, docs, lib] = &ran.project.checkouts[..] else {
        panic!("three checkouts")
    };
    let stack = |checkout: &CheckoutRepo| -> Vec<String> {
        let newest = checkout.head(&head).unwrap().unwrap();
        checkout
            .stack(&newest)
            .unwrap()
            .into_iter()
            .map(|change| change.description.trim().to_owned())
            .collect()
    };
    assert_eq!(stack(docs), ["docs: b"]);
    assert_eq!(stack(home), ["feat: b at home"]);
    assert_eq!(lib.workspaces().unwrap(), [""; 0]);
    assert_eq!(lib.run_heads().unwrap(), [""; 0]);
    for (checkout, trunk) in ran.project.checkouts.iter().zip(&ran.trunks) {
        assert_eq!(&checkout.trunk().unwrap(), trunk);
    }
    // The turn that entered `docs` left its link beside the home's.
    let repos: Vec<Option<&str>> =
        ran.links.iter().map(|link| link.repo.as_deref()).collect();
    assert_eq!(repos, [Some("repo-docs"), None].repeat(5));
}

/// A repository entered again, before the run starts and while it goes,
/// with new objects each time, is entered once: each turn leaves one
/// link there. A second repository under the first's name is refused.
#[test]
fn entering_twice_is_entering_once() {
    let root = tempfile::tempdir().unwrap();
    let project = Arc::new(Project::new(root.path()));
    let llm = ScriptedModel::new()
        .turn(|t| {
            t.tool_call(ENTER_REPOSITORY, json!({ "name": "docs" }))
                .tool_call(ENTER_REPOSITORY, json!({ "name": "docs" }))
        })
        .turn(|t| t.text("done"));
    runtime().block_on(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let home = project.workspace(0).await;
        project.enter(&home, 0).await.unwrap();
        project.enter(&home, 0).await.unwrap();
        let named_again = home
            .enter("repo-lib", "docs", project.workspace(2).await)
            .await
            .unwrap_err();
        assert_eq!(
            named_again.to_string(),
            "the run works in another repository named docs"
        );
        assert!(!project.dir(1).exists(), "made as the run starts");
        let outcome = project
            .agent(llm.clone(), &home)
            .run("work", &store)
            .await
            .unwrap();
        assert_eq!(outcome.text, "done");
        let entries = store
            .plugin_entries(&outcome.run.0, WORKSPACE_PLUGIN)
            .await
            .unwrap();
        let repos: Vec<Option<String>> = links(&entries)
            .into_iter()
            .map(|(_, link)| link.repo)
            .collect();
        let docs = Some("repo-docs".to_owned());
        assert_eq!(repos, [docs.clone(), None, docs, None]);
        assert_eq!(project.checkouts[2].workspaces().unwrap(), [""; 0]);
    });
}

/// A run that answers with work left at home and in `docs` is held once,
/// with `docs`' path under `@docs/` and how to commit it. At the end
/// each is committed apart; the home's message comes back empty, which
/// fails the home's commit and not `docs`': the home cannot land, `docs`
/// can.
#[test]
fn a_failed_commit_at_home_does_not_skip_an_entered_repository() {
    let root = tempfile::tempdir().unwrap();
    let project = Arc::new(Project::new(root.path()));
    let put = |repository: Option<&str>, path: &str| json!({ "repository": repository, "path": path, "content": "two\n" });
    let llm = ScriptedModel::new()
        .turn(|t| {
            t.tool_call(ENTER_REPOSITORY, json!({ "name": "docs" }))
                .tool_call("put", put(Some("docs"), "dir/c.txt"))
                .tool_call("put", put(None, "b.txt"))
        })
        .turn(|t| t.text("done"))
        .turn(|t| t.text("still done"))
        .turn(|t| t.text(" "))
        .turn(|t| t.text("docs: c"));
    runtime().block_on(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let home = project.workspace(0).await;
        // The host's own handle on the run's workspace in `docs`.
        let docs = project.workspace(1).await;
        home.enter("repo-docs", "docs", docs.clone()).await.unwrap();
        let outcome = project
            .agent(llm.clone(), &home)
            .run("work", &store)
            .await
            .unwrap();
        assert_eq!(llm.remaining(), 0, "{:?}", outcome.stop);
        let held = format!(
            "{COMMIT_FIRST} Uncommitted: b.txt, @docs/dir/c.txt. \
             {COMMIT_THERE}"
        );
        assert!(
            read_by(&llm).contains(&(held, false)),
            "{:#?}",
            read_by(&llm)
        );
        assert!(
            home.unlandable().await.is_some(),
            "the home's commit failed"
        );
        assert_eq!(docs.unlandable().await, None);
        let head = Head::Run(outcome.run.clone());
        let newest = project.checkouts[1].head(&head).unwrap().unwrap();
        let stack = project.checkouts[1].stack(&newest).unwrap();
        assert_eq!(stack.len(), 1);
        assert_eq!(stack[0].description.trim(), "docs: c");
        assert_eq!(
            project.repositories[1]
                .newest(&outcome.run, RUN)
                .await
                .unwrap(),
            Newest::Commit(newest)
        );
        assert_eq!(
            project.repositories[0]
                .newest(&outcome.run, RUN)
                .await
                .unwrap(),
            Newest::Uncommitted
        );
    });
}

/// The other way around: the message for `docs` comes back empty. The
/// home's work is committed, `docs`' stays in `@`, its own workspace
/// says why it cannot land, and the record names the repository.
#[test]
fn a_failed_commit_in_an_entered_repository_is_its_own() {
    let root = tempfile::tempdir().unwrap();
    let project = Arc::new(Project::new(root.path()));
    let put = |repository: Option<&str>| json!({ "repository": repository, "path": "b.txt", "content": "two\n" });
    let llm = ScriptedModel::new()
        .turn(|t| {
            t.tool_call(ENTER_REPOSITORY, json!({ "name": "docs" }))
                .tool_call("put", put(Some("docs")))
                .tool_call("put", put(None))
        })
        .turn(|t| t.text("done"))
        .turn(|t| t.text("still done"))
        .turn(|t| t.text("feat: b"))
        .turn(|t| t.text(""));
    runtime().block_on(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let home = project.workspace(0).await;
        let docs = project.workspace(1).await;
        home.enter("repo-docs", "docs", docs.clone()).await.unwrap();
        let outcome = project
            .agent(llm.clone(), &home)
            .run("work", &store)
            .await
            .unwrap();
        assert_eq!(llm.remaining(), 0, "{:?}", outcome.stop);
        assert_eq!(home.unlandable().await, None);
        let why = docs.unlandable().await.expect("docs' commit failed");
        let entries = store
            .plugin_entries(&outcome.run.0, WORKSPACE_PLUGIN)
            .await
            .unwrap();
        let (_, last) = entries.last().unwrap();
        let record: serde_json::Value = serde_json::from_str(last).unwrap();
        assert_eq!(
            record,
            json!({
                "workspace": RUN,
                "repo": "repo-docs",
                "repository": "docs",
                "finalization_error": why,
            })
        );
        assert_eq!(files(&project.dir(1)).get("b.txt"), Some(&"two\n"));
    });
}

/// heiko closes with `docs` entered and `b.txt` written there, not
/// committed. The next process opens both checkouts again, enters
/// `docs` before the run starts and goes on with the run: the file is
/// still there, in `@`, and the run's commit takes it.
#[test]
fn a_restart_keeps_an_entered_workspace_and_its_edits() {
    let root = tempfile::tempdir().unwrap();
    let restart = Restart {
        edit: Some((Some(0), "dir/c.txt", "one\n")),
        turns: Vec::new(),
    };
    let llm = ScriptedModel::new()
        .turn(|t| {
            t.tool_call(ENTER_REPOSITORY, json!({ "name": "docs" }))
                .tool_call(
                    "put",
                    json!({
                        "repository": "docs",
                        "path": "b.txt",
                        "content": "two\n",
                    }),
                )
        })
        .turn(|t| t.dropped())
        .turn(|t| {
            t.tool_call(
                "vcs_commit",
                json!({ "message": "docs: both", "repository": "docs" }),
            )
        })
        .turn(|t| t.text("done"));
    let ran = run(root.path(), &llm, Some(&restart), Some(vec![0]));
    assert_eq!(llm.remaining(), 0, "{:?}", ran.stop);
    let docs = &ran.project.checkouts[1];
    let newest = docs.head(&Head::Run(ran.run.clone())).unwrap().unwrap();
    let stack = docs.stack(&newest).unwrap();
    assert_eq!(stack.len(), 1, "{stack:?}");
    assert_eq!(
        at_commit(docs, &newest),
        Tree::from([
            ("a.txt", "one\n"),
            ("b.txt", "two\n"),
            ("dir/c.txt", "one\n")
        ])
    );
    // The turn after the restart is the one that saw the file written
    // while heiko was closed.
    let changed: Vec<bool> = ran
        .links
        .iter()
        .filter(|link| link.repo.is_some())
        .map(|link| link.changed)
        .collect();
    assert_eq!(changed, [true, false, true, false]);
}

/// A fork at a checkpoint whose last inherited link is one in an entered
/// repository starts at home on the home's own last link, the turn
/// before: the entered repository's commit is not in the home's
/// checkout.
#[test]
fn a_fork_starts_on_the_homes_link_not_an_entered_repositorys() {
    let root = tempfile::tempdir().unwrap();
    let project = Arc::new(Project::new(root.path()));
    let put = |repository: Option<&str>, content: &str| json!({ "repository": repository, "path": "b.txt", "content": content });
    let llm = ScriptedModel::new()
        .turn(|t| {
            t.tool_call(ENTER_REPOSITORY, json!({ "name": "docs" }))
                .tool_call("put", put(None, "one\n"))
        })
        .turn(|t| {
            t.tool_call("put", put(None, "two\n"))
                .tool_call("put", put(Some("docs"), "two\n"))
        })
        .turn(|t| t.dropped());
    runtime().block_on(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let home = project.workspace(0).await;
        let outcome = project
            .agent(llm.clone(), &home)
            .run("work", &store)
            .await
            .unwrap();
        let entries = store
            .plugin_entries(&outcome.run.0, WORKSPACE_PLUGIN)
            .await
            .unwrap();
        let linked = links(&entries);
        // Turn 2's link in `docs`, stored before the home's.
        let (seq, at) = linked[2].clone();
        assert_eq!((at.turn, at.repo.as_deref()), (2, Some("repo-docs")));
        let fork = project.repositories[0]
            .run_workspace(RunSpec {
                name: "fork".into(),
                kind: RunKind::Chat,
            })
            .await
            .unwrap();
        let fork_llm = ScriptedModel::new().turn(|t| t.dropped());
        project
            .agent(fork_llm, &fork)
            .fork(&Checkpoint::at(outcome.run.clone(), seq))
            .start("go on", &store)
            .outcome()
            .await
            .unwrap();
        assert_eq!(
            files(&fork.dir()),
            Tree::from([("a.txt", "one\n"), ("b.txt", "one\n")]),
            "turn 1's files at home"
        );
    });
}

/// A run's workspace kept by another VCS.
struct Foreign;

impl vcs::RunWorkspace for Foreign {
    fn name(&self) -> &str {
        RUN
    }

    fn dir(&self) -> PathBuf {
        PathBuf::from("/nowhere")
    }

    fn turns(&self) -> TurnHooks {
        TurnHooks::default()
    }

    fn agent_plugins(&self) -> Vec<Box<dyn Plugin>> {
        Vec::new()
    }

    fn enter<'a>(
        &'a self,
        _repo: &'a str,
        _name: &'a str,
        _other: Workspace,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn conflicts(&self) -> HostFuture<'_, anyhow::Result<Vec<String>>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn fork_child(
        &self,
        _name: String,
    ) -> HostFuture<'_, Result<ChildWorkspace, String>> {
        Box::pin(async { Err("no".to_owned()) })
    }

    fn unlandable(&self) -> HostFuture<'_, Option<String>> {
        Box::pin(async { None })
    }

    fn keep_work<'a>(
        &'a self,
        _run: &'a RunId,
        _base: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<String>>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn drop_work<'a>(
        &'a self,
        _run: &'a RunId,
        _base: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }
}

/// What cannot be entered: a workspace another VCS keeps, one under
/// another name than the run's, and the home's own checkout. None of
/// them is kept: the run's turn links only its home.
#[test]
fn a_workspace_that_is_not_the_runs_in_another_checkout_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let project = Arc::new(Project::new(root.path()));
    runtime().block_on(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let home = project.workspace(0).await;
        let refused = |other: Workspace| {
            let home = home.clone();
            async move {
                let error = home.enter("repo-docs", "docs", other).await;
                error.unwrap_err().to_string()
            }
        };
        assert_eq!(
            refused(Arc::new(Foreign)).await,
            "the run's workspace in docs is not a jj workspace"
        );
        let renamed = project.repositories[1]
            .run_workspace(RunSpec {
                name: "other".into(),
                kind: RunKind::Chat,
            })
            .await
            .unwrap();
        assert_eq!(
            refused(renamed).await,
            "the run's workspace in docs is named other, not run"
        );
        assert_eq!(
            refused(project.workspace(0).await).await,
            "docs is the repository the run started in"
        );
        let llm = ScriptedModel::new().turn(|t| t.text("done"));
        let outcome =
            project.agent(llm, &home).run("work", &store).await.unwrap();
        let entries = store
            .plugin_entries(&outcome.run.0, WORKSPACE_PLUGIN)
            .await
            .unwrap();
        let linked = links(&entries);
        assert_eq!(linked.len(), 1);
        assert_eq!(linked[0].1.repo, None);
        assert_eq!(project.checkouts[1].workspaces().unwrap(), [""; 0]);
    });
}

/// Every tool but `vcs_land` takes `repository`, optional, described the
/// same; `vcs_land` takes none.
#[test]
fn every_tool_but_land_takes_a_repository() {
    let root = tempfile::tempdir().unwrap();
    let project = Project::new(root.path());
    let home = runtime().block_on(project.workspace(0));
    let mut seen = 0;
    for plugin in home.agent_plugins() {
        for tool in plugin.tools() {
            seen += 1;
            let schema = tool.parameters();
            let property = &schema["properties"]["repository"];
            if tool.name() == vcs::LAND {
                assert!(property.is_null(), "{schema}");
                continue;
            }
            // A doc comment's line break stays in the description.
            let description = property["description"].as_str().unwrap();
            assert_eq!(
                description.replace('\n', " "),
                "Repository of the project to act in, by name (default: the \
                 project's first repository)",
                "{}: {schema}",
                tool.name()
            );
            let required = schema["required"].as_array();
            assert!(
                required.is_none_or(|all| !all.contains(&json!("repository"))),
                "{}: {schema}",
                tool.name()
            );
        }
    }
    assert_eq!(seen, 11);
}

/// Under ADR 0076 all project repositories are mounted uniformly, so
/// passing the first repository's own name (with or without a trailing
/// slash) to VCS tools resolves to the home workspace instead of
/// failing with "does not have a repository named ...".
#[test]
fn home_repository_is_addressable_by_name() {
    let root = tempfile::tempdir().unwrap();
    let project = Arc::new(Project::new(root.path()));
    runtime().block_on(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let home = project.workspace(0).await;
        home.set_home_name("rust-dev-tools.nix");
        let second = project.workspace(1).await;
        home.enter("repo-docs", "docs", second).await.unwrap();
        let llm = ScriptedModel::new()
            .turn(|t| {
                t.tool_call(
                    "vcs_log",
                    serde_json::json!({ "repository": "rust-dev-tools.nix" }),
                )
            })
            .turn(|t| {
                t.tool_call(
                    "vcs_log",
                    serde_json::json!({ "repository": "rust-dev-tools.nix/" }),
                )
            })
            .turn(|t| {
                t.tool_call(
                    "vcs_log",
                    serde_json::json!({ "repository": "docs" }),
                )
            })
            .turn(|t| t.text("done"));
        let outcome = project
            .agent(llm.clone(), &home)
            .run("inspect both repos", &store)
            .await
            .unwrap();
        assert_eq!(outcome.text, "done");
        let results: Vec<_> = llm
            .requests()
            .last()
            .unwrap()
            .transcript
            .iter()
            .filter_map(|msg| match msg {
                heiko_ai::message::Message::ToolResult(r)
                    if r.tool_name == "vcs_log" =>
                {
                    Some(r.clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(results.len(), 3);
        for res in results {
            assert!(!res.is_error, "{:?}", res.content);
        }
    });
}

/// ADR 0077: `has_run_commits`, `replay_run`, and `keep_local_bookmark`
/// operate uniformly across mounted repositories without ever moving
/// local `main`.
#[test]
fn multi_repo_replay_and_local_bookmark_never_touch_main() {
    let root = tempfile::tempdir().unwrap();
    let project = Arc::new(Project::new(root.path()));
    runtime().block_on(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let home = project.workspace(0).await;
        home.set_home_name("core");
        project.enter(&home, 0).await.unwrap();
        project.enter(&home, 1).await.unwrap();

        let core_trunk_before = project.repositories[0].trunk().await.unwrap();
        let docs_trunk_before = project.repositories[1].trunk().await.unwrap();

        let llm = ScriptedModel::new()
            .turn(|t| {
                t.tool_call(
                    "put",
                    json!({ "path": "core.txt", "content": "v1\n" }),
                )
            })
            .turn(|t| {
                t.tool_call(
                    "vcs_commit",
                    json!({ "message": "feat(core): add core.txt", "repository": "core" }),
                )
            })
            .turn(|t| {
                t.tool_call(
                    "put",
                    json!({ "repository": "docs", "path": "docs.md", "content": "doc\n" }),
                )
            })
            .turn(|t| {
                t.tool_call(
                    "vcs_commit",
                    json!({ "message": "docs: add docs.md", "repository": "docs" }),
                )
            })
            .turn(|t| t.text("done"));

        let outcome = project
            .agent(llm, &home)
            .run("ship across core and docs", &store)
            .await
            .unwrap();
        let run = &outcome.run;

        assert!(project.repositories[0].has_run_commits(run).await.unwrap());
        assert!(project.repositories[1].has_run_commits(run).await.unwrap());
        assert!(!project.repositories[2].has_run_commits(run).await.unwrap());

        let replayed_core = project.repositories[0]
            .replay_run(run, None)
            .await
            .unwrap();
        let replayed_docs = project.repositories[1]
            .replay_run(run, None)
            .await
            .unwrap();
        assert_eq!(replayed_core.commits.len(), 1);
        assert_eq!(replayed_docs.commits.len(), 1);

        // Local-only bookmark keeps commits under `ship/...` and refuses `main`.
        assert!(
            project.repositories[0]
                .keep_local_bookmark(run, "main")
                .await
                .is_err()
        );
        let saved = project.repositories[0]
            .keep_local_bookmark(run, "ship/is-10-feature")
            .await
            .unwrap();
        assert!(saved.is_some());
        assert_eq!(
            project.repositories[2]
                .keep_local_bookmark(run, "ship/is-10-feature")
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            project.repositories[0].trunk().await.unwrap(),
            core_trunk_before,
            "local main must never move"
        );
        assert_eq!(
            project.repositories[1].trunk().await.unwrap(),
            docs_trunk_before,
            "local main must never move"
        );
    });
}

/// Across random multi-repo edits, empty turns, and write-then-revert
/// cycles:
/// - `has_run_commits(run)` matches `!replay_run(run, None).commits.is_empty()`,
/// - `keep_local_bookmark(run, "main")` is refused whenever the repo has
///   commits and never mutates local `trunk()`,
/// - `keep_local_bookmark(run, "ship/feat")` creates a bookmark iff the
///   repo has commits, and that bookmark survives `sweep` with its
///   colocated Git ref intact.
#[hegel::test(test_cases = 20)]
fn non_main_bookmarks_and_has_run_commits_oracle(tc: hegel::TestCase) {
    use hegel::generators as gs;
    use heiko_ui_plugin::vcs::{Keep, Owner, Standing};

    let root = tempfile::tempdir().unwrap();
    let project = Arc::new(Project::new(root.path()));
    let repo_names = ["core", "docs", "lib"];
    let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(5));

    let mut llm = ScriptedModel::new();
    for s in 0..steps {
        let repo_idx = tc.draw(gs::integers::<usize>().max_value(2));
        let repo_name = repo_names[repo_idx];
        let action = tc.draw(gs::integers::<u8>().max_value(2));
        match action {
            0 => {
                // Write a file and commit in `repo_name`.
                let path = if tc.draw(gs::booleans()) {
                    "a.txt"
                } else {
                    "b.txt"
                };
                let content = match tc.draw(gs::integers::<u8>().max_value(2)) {
                    0 => "",
                    1 => "one\n",
                    _ => "two\n",
                };
                let mut put_args = json!({
                    "path": path,
                    "content": content,
                });
                if repo_idx > 0 {
                    put_args["repository"] = json!(repo_name);
                }
                llm = llm.turn(move |t| t.tool_call("put", put_args));
                let msg = format!("step {s} in {repo_name}");
                llm = llm.turn(move |t| {
                    t.tool_call(
                        "vcs_commit",
                        json!({ "message": msg, "repository": repo_name }),
                    )
                });
            }
            1 => {
                // Write `a.txt` to `"two\n"`, then revert it back to `"one\n"`,
                // then commit (tests net-empty / no-op commit behavior).
                let mut put1 = json!({ "path": "a.txt", "content": "two\n" });
                let mut put2 = json!({ "path": "a.txt", "content": "one\n" });
                if repo_idx > 0 {
                    put1["repository"] = json!(repo_name);
                    put2["repository"] = json!(repo_name);
                }
                llm = llm
                    .turn(move |t| t.tool_call("put", put1))
                    .turn(move |t| t.tool_call("put", put2))
                    .turn(move |t| {
                        t.tool_call(
                            "vcs_commit",
                            json!({
                                "message": format!("revert {s} in {repo_name}"),
                                "repository": repo_name,
                            }),
                        )
                    });
            }
            _ => {
                // No-op read-only VCS inspection turn.
                llm = llm.turn(move |t| {
                    t.tool_call(
                        "vcs_status",
                        json!({ "repository": repo_name }),
                    )
                });
            }
        }
    }
    llm = llm.turn(|t| t.text("done"));

    runtime().block_on(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let home = project.workspace(0).await;
        home.set_home_name("core");
        project.enter(&home, 0).await.unwrap();
        project.enter(&home, 1).await.unwrap();

        let trunks_before: Vec<String> = vec![
            project.repositories[0].trunk().await.unwrap(),
            project.repositories[1].trunk().await.unwrap(),
            project.repositories[2].trunk().await.unwrap(),
        ];

        let outcome = project
            .agent(llm, &home)
            .run("multi-repo edits", &store)
            .await
            .unwrap();
        let run = &outcome.run;

        for (i, repo) in project.repositories.iter().enumerate() {
            let has = repo.has_run_commits(run).await.unwrap();
            let replayed = repo.replay_run(run, None).await;
            if has {
                let replayed = replayed.unwrap_or_else(|err| {
                    panic!(
                        "repo {i}: has_run_commits=true but replay_run failed: {err:#}"
                    )
                });
                assert!(
                    !replayed.commits.is_empty(),
                    "repo {i}: has_run_commits=true but replay_run returned 0 commits"
                );
            } else {
                assert!(
                    replayed.is_err(),
                    "repo {i}: has_run_commits=false but replay_run succeeded"
                );
            }

            // `keep_local_bookmark(..., "main")` refuses whenever commits exist
            // and never moves local trunk.
            let main_res = repo.keep_local_bookmark(run, "main").await;
            if has {
                assert!(
                    main_res.is_err(),
                    "repo {i}: keep_local_bookmark must refuse `main`"
                );
            } else {
                assert_eq!(main_res.unwrap(), None);
            }

            // `ship/feat` bookmark is created iff `has` is true.
            let saved = repo
                .keep_local_bookmark(run, "ship/feat")
                .await
                .unwrap();
            assert_eq!(saved.is_some(), has);

            // Sweep the finished run's workspace & run-head, then verify
            // local `trunk()` never moved and `ship/feat` survived as a
            // colocated Git ref.
            let held = repo.held().await.unwrap();
            repo.sweep(
                vec![Owner {
                    run: run.to_string(),
                    workspaces: vec![RUN.into()],
                    standing: Standing::Landed,
                    keep: Keep::Workspace("default".into()),
                }],
                held,
            )
            .await
            .unwrap();

            assert_eq!(
                repo.trunk().await.unwrap(),
                trunks_before[i],
                "repo {i}: local main must never move"
            );
            if let Some(commit_hex) = saved {
                let kept = project.checkouts[i]
                    .bookmark("ship/feat")
                    .unwrap();
                assert_eq!(
                    kept.as_deref(),
                    Some(commit_hex.as_str()),
                    "repo {i}: ship/feat bookmark must survive sweep"
                );
            } else {
                assert_eq!(
                    project.checkouts[i].bookmark("ship/feat").unwrap(),
                    None,
                    "repo {i}: untouched repo must not get a ship/feat bookmark"
                );
            }
        }
    });
}
