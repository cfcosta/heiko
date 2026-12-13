//! Fixtures the vcs tests share: a checkout imported from a fresh git
//! repository, a coding agent on a run's workspace, the merge model
//! (`merge`), and the operation log as another program reads it
//! (`ops`).

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
// Each test crate uses only some of these.
#![allow(dead_code)]

pub mod jj_cli;
pub mod merge;
pub mod ops;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
};

use heiko_agent::{
    agent::Agent,
    error::ToolError,
    plugin::{Plugin, PluginCtx, PluginError, PluginRun, RunPlan},
    tool::{AgentTool, RunId, ToolCtx},
};
use heiko_ai::message::InputBlock;
use heiko_sub_agents::{ChildFuture, ChildModel, Ending, SubAgents};
use heiko_testing::{block_on_io, git::git, scripted::ScriptedModel};
use heiko_tools_host::{path::Root, plugin::CodingTools};
use heiko_ui_plugin::{
    RunKind,
    vcs::{self, Link, SpawnNotes, Vcs as _},
};
use heiko_vcs::{
    CheckoutRepo,
    Head,
    Identity,
    JjEnv,
    JjRunWorkspace,
    JjVcs,
    RunWorkspace,
    Vcs,
    VcsPlugin,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;

/// A run's workspace as the kernel holds it.
pub type Workspace = Arc<dyn vcs::RunWorkspace>;

/// Initializes a git repository at `dir` with one commit `message` holding
/// `files`.
pub fn init_git_repo(dir: &Path, files: &[(&str, &str)], message: &str) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "--quiet"]);
    for (path, text) in files {
        write_file(&dir.join(path), text);
    }
    git(dir, &["add", "."]);
    git(dir, &["commit", "--quiet", "-m", message]);
}

/// A checkout imported from a git repository whose one commit,
/// `first`, holds `files`.
pub fn checkout_with(home: &Path, files: &[(&str, &str)]) -> CheckoutRepo {
    let src = home.join("src");
    init_git_repo(&src, files, "first");
    heiko_vcs::CheckoutRepo::import(
        src.to_str().unwrap(),
        home.join("p"),
        Identity::default(),
    )
    .unwrap()
}

/// Opens `checkout`'s main workspace with `identity` and catches it up onto
/// trunk as the host does before the main chat's first turn.
pub fn catch_up_main(checkout: &CheckoutRepo, identity: Identity) -> Vcs {
    let main = block_on_io(Vcs::open(checkout.main_dir(), identity)).unwrap();
    let trunk = checkout.trunk().unwrap();
    block_on_io(main.move_onto(trunk, checkout.trunk_name().unwrap(), true))
        .unwrap();
    main
}

/// Recursively copies `src` into `dst`.
pub fn copy_dir_all(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir_all(&path, &target);
        } else {
            std::fs::copy(&path, &target).unwrap();
        }
    }
}

/// Copies a pre-imported `(src, p)` template directory into `home`, rewrites
/// `p/main/.git/config`'s `origin` URL to `home/src`, and opens `CheckoutRepo`.
pub fn open_seeded_checkout(template: &Path, home: &Path) -> CheckoutRepo {
    copy_dir_all(&template.join("src"), &home.join("src"));
    copy_dir_all(&template.join("p"), &home.join("p"));
    let config_path = home.join("p/main/.git/config");
    if let Ok(config) = std::fs::read_to_string(&config_path) {
        let old = std::fs::canonicalize(template.join("src"))
            .unwrap_or_else(|_| template.join("src"));
        let new = std::fs::canonicalize(home.join("src"))
            .unwrap_or_else(|_| home.join("src"));
        let updated =
            config.replace(&*old.to_string_lossy(), &new.to_string_lossy());
        std::fs::write(&config_path, updated).unwrap();
    }
    CheckoutRepo::open(home.join("p"), Identity::default()).unwrap()
}

/// A checkout whose trunk holds `a.txt`, `one`.
pub fn checkout(home: &Path) -> CheckoutRepo {
    static TEMPLATE: std::sync::OnceLock<tempfile::TempDir> =
        std::sync::OnceLock::new();
    let template = TEMPLATE
        .get_or_init(|| {
            let root = tempfile::tempdir().unwrap();
            let _ = checkout_with(root.path(), &[("a.txt", "one\n")]);
            root
        })
        .path();
    open_seeded_checkout(template, home)
}

/// The checkout's Git refs under `prefix`, as `git for-each-ref` lists
/// them, by name, at their commits. Read in-process via `gix` to avoid
/// spawning a `git` subprocess on every stateful-model step.
pub fn git_refs(
    checkout: &CheckoutRepo,
    prefix: &str,
) -> std::collections::BTreeMap<String, String> {
    let repo = gix::open(checkout.main_dir()).unwrap();
    let references = repo.references().unwrap();
    references
        .prefixed(prefix)
        .unwrap()
        .filter_map(|reference| {
            let reference = reference.unwrap();
            let name = reference.name().as_bstr().to_string();
            let id = reference.target().try_id()?.to_owned();
            Some((name, id.to_string()))
        })
        .collect()
}

/// No run's head is a branch to Git, nor a bookmark to jj (ADR 0043):
/// none of the refs `git branch -a` lists, local and remote-tracking
/// branches, is under `heiko/`, and the checkout has no `heiko/` bookmark.
/// (`git branch` itself fails while `main/`'s `HEAD` is jj's unborn
/// root, before the main chat's first catch-up.)
pub fn assert_no_run_branches(checkout: &CheckoutRepo) {
    let repo = gix::open(checkout.main_dir()).unwrap();
    let references = repo.references().unwrap();
    for prefix in ["refs/heads/", "refs/remotes/"] {
        for reference in references.prefixed(prefix).unwrap() {
            let reference = reference.unwrap();
            let name = reference.name().as_bstr().to_string();
            assert!(
                !name.contains("heiko/"),
                "git branch -a lists a run's head: {name}"
            );
        }
    }
    assert_eq!(
        checkout.bookmarks("heiko/").unwrap(),
        Vec::<String>::new(),
        "a run's head is a bookmark"
    );
}

/// The coding agent on `workspace`, with the model's vcs tools when
/// `vcs`.
pub fn coder(llm: ScriptedModel, workspace: &RunWorkspace, vcs: bool) -> Agent {
    let agent = Agent::new(llm)
        .name("coder")
        .plugin(CodingTools::new(Root::new(workspace.dir())));
    let agent = if vcs {
        agent.plugin(VcsPlugin::new(workspace.vcs().clone()))
    } else {
        agent
    };
    agent.plugin(workspace.clone())
}

/// A chat's workspace `name` in `checkout`, as the kernel asks it: what
/// a test's caller of `spawn` works in.
pub fn caller_in(checkout: &CheckoutRepo, name: &str) -> Workspace {
    let workspace = JjRunWorkspace::new(
        checkout.clone().into(),
        name,
        RunKind::Chat,
        Identity::default(),
    )
    .unwrap();
    Arc::new(workspace)
}

/// The coding agent on `workspace`, with the VCS's parts after the
/// coding tools, as the host builds a run.
pub fn coder_in(
    llm: ScriptedModel,
    workspace: &dyn vcs::RunWorkspace,
) -> Agent {
    let agent = Agent::new(llm)
        .name("coder")
        .plugin(CodingTools::new(Root::new(workspace.dir())));
    workspace
        .agent_plugins()
        .into_iter()
        .fold(agent, Agent::boxed_plugin)
}

/// What jj says in `spawn`'s description.
pub fn notes() -> SpawnNotes {
    JjVcs {
        identity: Identity::default(),
    }
    .spawn_notes()
}

/// A sub-agent factory that builds its agent at once, as `Spawn` takes
/// one: a future that is ready.
pub fn ready_child(
    child: impl Fn(Workspace, &ChildModel) -> Result<Agent, ToolError>
    + Send
    + Sync
    + 'static,
) -> impl Fn(Workspace, &ChildModel) -> ChildFuture + Send + Sync + 'static {
    move |workspace, model| {
        Box::pin(std::future::ready(child(workspace, model)))
    }
}

/// Keeps the id of the run it starts in: what a test knows a
/// sub-agent's run by.
#[derive(Clone, Default)]
pub struct RunOf(Arc<std::sync::Mutex<Option<RunId>>>);

impl RunOf {
    /// The run it started in, once it has.
    pub fn run(&self) -> Option<RunId> {
        self.0.lock().unwrap().clone()
    }

    /// The run it started in, waiting for it to start: within ten
    /// seconds, or the test fails.
    pub async fn started(&self) -> RunId {
        for _ in 0..1000 {
            if let Some(run) = self.run() {
                return run;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the sub-agent never started")
    }
}

#[async_trait::async_trait]
impl Plugin for RunOf {
    fn name(&self) -> &str {
        "test-run-of"
    }

    async fn start(
        &self,
        _plan: &mut RunPlan,
        ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        *self.0.lock().unwrap() = Some(ctx.run.clone());
        Ok(Box::new(()))
    }
}

/// Sub-agents whose endings come out of the receiver as they end, once
/// their work is checked: what the host hears, to land them.
pub fn heard_sub_agents()
-> (SubAgents, mpsc::UnboundedReceiver<(RunId, Ending)>) {
    let (sender, ends) = mpsc::unbounded_channel();
    let agents = SubAgents::new(
        None,
        Some(Arc::new(move |run: &RunId, ending: &Ending| {
            let _ = sender.send((run.clone(), ending.clone()));
        })),
    );
    (agents, ends)
}

/// The turn links among a run's records, with their sequence numbers.
pub fn links(entries: &[(i64, String)]) -> Vec<(i64, Link)> {
    entries
        .iter()
        .filter_map(|(seq, body)| Link::parse(body).map(|link| (*seq, link)))
        .collect()
}

/// A run's head ref for `run`.
pub fn run_head(run: &str) -> Head {
    Head::Run(RunId(run.into()))
}

/// Creates parent directories and writes `bytes` to `path`.
pub fn write_file(path: &Path, bytes: impl AsRef<[u8]>) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, bytes).unwrap();
}

/// A multi-threaded tokio runtime for synchronous property tests.
pub fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// A TOML basic string: JSON's escapes are TOML's too.
pub fn toml_quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap()
}

/// A description as jj stores it: trailing whitespace trimmed, one final
/// newline unless empty.
pub fn stored_description(message: &str) -> String {
    let trimmed = message.trim_end();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}\n")
    }
}

/// Whether `path` is `name` or under it (`.` is everything).
pub fn path_under(path: &str, name: &str) -> bool {
    name == "." || path == name || path.starts_with(&format!("{name}/"))
}

/// `(path, kind)` pairs from a tool's `details[key]` array.
pub fn listed_changes(details: &Value, key: &str) -> Vec<(String, String)> {
    details[key]
        .as_array()
        .unwrap_or_else(|| panic!("no `{key}` in {details}"))
        .iter()
        .map(|change| {
            (
                change["path"].as_str().unwrap().to_owned(),
                change["kind"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// An isolated [`Identity`] whose jj config and home live under `home`
/// and `config`, with no host system config.
pub fn isolated_identity(home: PathBuf, config: PathBuf) -> Identity {
    Identity {
        name: "Heiko".into(),
        email: "heiko@localhost".into(),
        env: JjEnv {
            config_dir: Some(config),
            home_dir: Some(home),
            system_dir: None,
            hostname: Some("desk".into()),
            username: Some("person".into()),
            vars: HashMap::new(),
        },
    }
}

/// `jj_lib::settings::UserSettings` with defaults and a single user layer.
pub fn jj_user_settings(
    name: &str,
    email: &str,
) -> jj_lib::settings::UserSettings {
    use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
    let mut config = StackedConfig::with_defaults();
    let mut user = ConfigLayer::empty(ConfigSource::User);
    user.set_value("user.name", name).unwrap();
    user.set_value("user.email", email).unwrap();
    config.add_layer(user);
    jj_lib::settings::UserSettings::from_config_and_home_dir(config, None)
        .unwrap()
}

/// Loads a jj-lib [`jj_lib::workspace::Workspace`] at `dir` with `settings`.
pub fn load_jj_workspace_with_settings(
    dir: &Path,
    settings: &jj_lib::settings::UserSettings,
) -> jj_lib::workspace::Workspace {
    use jj_lib::default_backend_factories::{
        default_backend_factories,
        default_working_copy_factories,
    };
    jj_lib::workspace::WorkspaceLoaderFactory::create(
        &jj_lib::workspace::DefaultWorkspaceLoaderFactory,
        dir,
    )
    .unwrap()
    .load(
        settings,
        &default_backend_factories(),
        &default_working_copy_factories(),
    )
    .unwrap()
}

/// Loads a jj-lib [`jj_lib::workspace::Workspace`] at `dir` as `name <email>`.
pub fn load_jj_workspace_as(
    dir: &Path,
    name: &str,
    email: &str,
) -> jj_lib::workspace::Workspace {
    let settings = jj_user_settings(name, email);
    load_jj_workspace_with_settings(dir, &settings)
}

/// Loads a jj-lib [`jj_lib::workspace::Workspace`] at `dir` as `host <host@localhost>`.
pub fn load_jj_workspace(dir: &Path) -> jj_lib::workspace::Workspace {
    load_jj_workspace_as(dir, "host", "host@localhost")
}

/// Loads the jj-lib [`jj_lib::repo::ReadonlyRepo`] at head for `dir` as `name <email>`.
pub fn load_jj_repo_as(
    dir: &Path,
    name: &str,
    email: &str,
) -> Arc<jj_lib::repo::ReadonlyRepo> {
    let workspace = load_jj_workspace_as(dir, name, email);
    pollster::block_on(workspace.repo_loader().load_at_head(None)).unwrap()
}

/// Loads the jj-lib [`jj_lib::repo::ReadonlyRepo`] at head for `dir` as `host <host@localhost>`.
pub fn load_jj_repo(dir: &Path) -> Arc<jj_lib::repo::ReadonlyRepo> {
    load_jj_repo_as(dir, "host", "host@localhost")
}

/// Calls tool `name` in `tools` with `args`, returning `(text, details)`
/// or the error's text.
pub fn call_tool(
    tools: &[Arc<dyn AgentTool>],
    name: &str,
    args: Value,
) -> Result<(String, Value), String> {
    let tool = tools
        .iter()
        .find(|tool| tool.name() == name)
        .unwrap_or_else(|| panic!("no tool {name}"));
    block_on_io(tool.call(args, ToolCtx::detached()))
        .map(|output| {
            let text = match &output.content[0] {
                InputBlock::Text(text) => text.text.clone(),
                other => panic!("expected text, got {other:?}"),
            };
            (text, output.details.unwrap_or(Value::Null))
        })
        .map_err(|err| err.to_string())
}

/// Calls tool `name` on `plugin`, returning its `details` or error text.
pub fn call_plugin_details(
    plugin: &VcsPlugin,
    name: &str,
    args: Value,
) -> Result<Value, String> {
    let tools = plugin.tools();
    call_tool(&tools, name, args).map(|(_, details)| details)
}

/// One workspace's [`Vcs`] handle and its tools.
pub struct ToolHarness {
    pub vcs: Vcs,
    pub tools: Vec<Arc<dyn AgentTool>>,
}

impl ToolHarness {
    pub fn new(vcs: Vcs) -> Self {
        let tools = VcsPlugin::new(vcs.clone()).tools();
        Self { vcs, tools }
    }

    pub fn find(&self, name: &str) -> Arc<dyn AgentTool> {
        self.tools
            .iter()
            .find(|tool| tool.name() == name)
            .unwrap_or_else(|| panic!("no tool {name}"))
            .clone()
    }

    pub fn call(
        &self,
        name: &str,
        args: Value,
    ) -> Result<(String, Value), String> {
        call_tool(&self.tools, name, args)
    }

    pub fn ok(&self, name: &str, args: Value) -> (String, Value) {
        let shown = args.to_string();
        self.call(name, args)
            .unwrap_or_else(|err| panic!("{name} {shown} failed: {err}"))
    }

    pub fn details(&self, name: &str, args: Value) -> Result<Value, String> {
        self.call(name, args).map(|(_, details)| details)
    }

    pub fn ok_details(&self, name: &str, args: Value) -> Value {
        self.ok(name, args).1
    }

    /// `@-`'s commit id, from `vcs_status`.
    pub fn parent_commit_id(&self) -> String {
        let status = self.ok_details("vcs_status", json!({}));
        status["parents"][0]["commit_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// Every change `vcs_log` lists (up to 100), newest first.
    pub fn log_changes(&self) -> Vec<Value> {
        self.ok_details("vcs_log", json!({ "limit": 100 }))["changes"]
            .as_array()
            .unwrap()
            .clone()
    }
}

/// Asserts that a tool call was refused by the tool (not an internal error).
pub fn assert_refused(result: Result<(String, Value), String>) {
    assert!(result.is_err(), "expected refusal, got {result:?}");
}

/// A fresh temporary jj repository initialized with [`Vcs::init`] and its tools.
pub struct TempVcsRepo {
    pub dir: tempfile::TempDir,
    pub harness: ToolHarness,
}

impl std::ops::Deref for TempVcsRepo {
    type Target = ToolHarness;
    fn deref(&self) -> &Self::Target {
        &self.harness
    }
}

impl TempVcsRepo {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let vcs =
            block_on_io(Vcs::init(dir.path(), Identity::default())).unwrap();
        let harness = ToolHarness::new(vcs);
        Self { dir, harness }
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn write(&self, name: &str, content: &str) {
        write_file(&self.path().join(name), content);
    }

    pub fn read(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.path().join(name)).ok()
    }

    pub fn call(
        &self,
        name: &str,
        args: Value,
    ) -> Result<(String, Value), String> {
        self.harness.call(name, args)
    }

    pub fn ok(&self, name: &str, args: Value) -> (String, Value) {
        self.harness.ok(name, args)
    }

    pub fn details(&self, name: &str, args: Value) -> Result<Value, String> {
        self.harness.details(name, args)
    }

    pub fn ok_details(&self, name: &str, args: Value) -> Value {
        self.harness.ok_details(name, args)
    }
}

/// Small 3-file tree fixture helpers shared by turn/repo model tests.
pub mod small_tree {
    use super::*;

    pub const PATHS: [&str; 3] = ["a.txt", "b.txt", "dir/c.txt"];
    pub const VALUES: [&str; 3] = ["", "one\n", "two\n"];
    pub type Tree = BTreeMap<&'static str, &'static str>;

    pub fn trunk_tree() -> Tree {
        Tree::from([("a.txt", "one\n")])
    }

    pub fn value(text: &[u8]) -> &'static str {
        VALUES
            .iter()
            .find(|v| v.as_bytes() == text)
            .unwrap_or_else(|| panic!("unexpected contents {text:?}"))
    }

    pub fn files(dir: &Path) -> Tree {
        PATHS
            .iter()
            .filter_map(|path| {
                let bytes = std::fs::read(dir.join(path)).ok()?;
                Some((*path, value(&bytes)))
            })
            .collect()
    }

    pub fn at_commit(checkout: &CheckoutRepo, commit: &str) -> Tree {
        PATHS
            .iter()
            .filter_map(|path| {
                let (bytes, _) = checkout.file_at(commit, path).unwrap()?;
                Some((*path, value(&bytes)))
            })
            .collect()
    }

    pub fn changed_paths(from: &Tree, to: &Tree) -> Vec<String> {
        PATHS
            .iter()
            .filter(|path| from.get(*path) != to.get(*path))
            .map(|path| (*path).to_owned())
            .collect()
    }
}

/// An isolated person's home and config directory for git/jj CLI tests.
pub struct Person {
    pub root: PathBuf,
    git_global_config: bool,
}

impl Person {
    /// Creates `home/` and `config/<sub_dir>/` under `root`.
    /// When `git_global_config` is true, `git` reads the person's global
    /// config under `HOME` / `XDG_CONFIG_HOME` instead of `/dev/null`.
    pub fn new(root: &Path, sub_dir: &str, git_global_config: bool) -> Self {
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("config").join(sub_dir)).unwrap();
        Self {
            root: root.to_owned(),
            git_global_config,
        }
    }

    pub fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    pub fn config(&self) -> PathBuf {
        self.root.join("config")
    }

    pub fn identity(&self) -> Identity {
        Identity {
            env: JjEnv {
                config_dir: Some(self.config()),
                home_dir: Some(self.home()),
                vars: [(
                    "XDG_CONFIG_HOME".to_owned(),
                    self.config().display().to_string(),
                )]
                .into(),
                ..JjEnv::default()
            },
            ..Identity::default()
        }
    }

    pub fn git_command(&self, dir: &Path) -> std::process::Command {
        let mut command = heiko_testing::git::command(dir);
        if self.git_global_config {
            command.env_remove("GIT_CONFIG_GLOBAL");
        }
        command
            .env("HOME", self.home())
            .env("XDG_CONFIG_HOME", self.config());
        command
    }

    pub fn git_output(
        &self,
        dir: &Path,
        args: &[&str],
    ) -> std::process::Output {
        self.git_command(dir).args(args).output().expect("git runs")
    }

    /// `git args` in `dir`, which must succeed; what it printed, trimmed.
    pub fn git(&self, dir: &Path, args: &[&str]) -> String {
        let output = self.git_output(dir, args);
        assert!(
            output.status.success(),
            "git {args:?} in {dir:?}: {output:?}"
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    /// `git args` in `dir`, when it succeeds.
    pub fn try_git(&self, dir: &Path, args: &[&str]) -> Option<String> {
        let output = self.git_output(dir, args);
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    /// The jj CLI as this person runs it in `dir`.
    pub fn jj(
        &self,
        jj: &Path,
        dir: &Path,
        args: &[&str],
    ) -> std::process::Output {
        std::process::Command::new(jj)
            .args(args)
            .current_dir(dir)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.home())
            .env("XDG_CONFIG_HOME", self.config())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("NO_COLOR", "1")
            .output()
            .expect("jj runs")
    }

    /// `jj args` in `dir`, which must succeed; what it printed.
    pub fn run_jj(&self, jj: &Path, dir: &Path, args: &[&str]) -> String {
        let output = self.jj(jj, dir, args);
        assert!(
            output.status.success(),
            "jj {args:?} in {dir:?}: {output:?}"
        );
        String::from_utf8(output.stdout).unwrap()
    }
}

/// Writes `Some(bytes)` to `dir/path` (creating parents) or removes `dir/path`
/// on `None` (ignoring `NotFound`).
pub fn write_opt_file(dir: &Path, path: &str, value: Option<&[u8]>) {
    let at = dir.join(path);
    match value {
        Some(bytes) => write_file(&at, bytes),
        None => match std::fs::remove_file(&at) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => panic!("{err}"),
        },
    }
}

/// Every file under `dir`, skipping `.jj` and `.git`, with its raw bytes.
pub fn list_dir_files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut next = vec![dir.to_owned()];
    while let Some(at) = next.pop() {
        for entry in std::fs::read_dir(&at).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let name = entry.file_name();
            if name == ".jj" || name == ".git" {
                continue;
            }
            if entry.file_type().unwrap().is_dir() {
                next.push(path);
            } else {
                let relative = path.strip_prefix(dir).unwrap();
                found.insert(
                    relative.to_string_lossy().into_owned(),
                    std::fs::read(&path).unwrap(),
                );
            }
        }
    }
    found
}

/// Dirty (staged, modified, or untracked) paths in a git working tree, via `gix`.
pub fn gix_dirty_paths(workdir: &Path) -> BTreeSet<String> {
    let repo = gix::open(workdir).unwrap();
    let items = repo
        .status(gix::progress::Discard)
        .unwrap()
        .untracked_files(gix::status::UntrackedFiles::Files)
        .index_worktree_rewrites(None)
        .tree_index_track_renames(
            gix::status::tree_index::TrackRenames::Disabled,
        )
        .into_iter(Vec::new())
        .unwrap();
    let mut paths = BTreeSet::new();
    for item in items {
        match item.unwrap() {
            gix::status::Item::TreeIndex(change) => {
                paths.insert(
                    String::from_utf8_lossy(change.location().as_ref())
                        .into_owned(),
                );
            }
            gix::status::Item::IndexWorktree(item) => {
                if item.summary().is_some() {
                    paths.insert(
                        String::from_utf8_lossy(item.rela_path().as_ref())
                            .into_owned(),
                    );
                }
            }
        }
    }
    paths
}

/// A canonicalized temporary directory with isolated `home/`, `config/`, and
/// `config/jj/` directories, an isolated [`Identity`], and optional `src/` git
/// repo and jj CLI helpers.
pub struct IsolatedWorld {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
    pub identity: Identity,
}

impl IsolatedWorld {
    /// Creates an isolated world with empty `home/`, `config/`, and `config/jj/`.
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("config").join("jj")).unwrap();
        let identity =
            isolated_identity(root.join("home"), root.join("config"));
        Self {
            _dir: dir,
            root,
            identity,
        }
    }

    /// Creates an isolated world and writes `config` to `config/jj/config.toml`.
    pub fn with_config(config: &str) -> Self {
        let world = Self::new();
        world.write_jj_config(config);
        world
    }

    /// Creates an isolated world with a `src/` git repo initialized with `files`.
    pub fn with_src(files: &[(&str, &str)]) -> Self {
        let world = Self::new();
        world.init_src(files);
        world
    }

    pub fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    pub fn config(&self) -> PathBuf {
        self.root.join("config")
    }

    pub fn jj_dir(&self) -> PathBuf {
        self.root.join("config").join("jj")
    }

    pub fn src(&self) -> PathBuf {
        self.root.join("src")
    }

    pub fn write_jj_config(&self, config: &str) {
        write_file(&self.jj_dir().join("config.toml"), config);
    }

    pub fn init_src(&self, files: &[(&str, &str)]) -> PathBuf {
        let src = self.src();
        init_git_repo(&src, files, "first");
        src
    }

    pub fn env_with(
        &self,
        system_dir: Option<PathBuf>,
        vars: &[(&str, String)],
    ) -> JjEnv {
        JjEnv {
            config_dir: Some(self.config()),
            home_dir: Some(self.home()),
            system_dir,
            hostname: Some("desk".into()),
            username: Some("person".into()),
            vars: vars
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect(),
        }
    }

    pub fn identity_with(
        &self,
        system_dir: Option<PathBuf>,
        vars: &[(&str, String)],
    ) -> Identity {
        Identity {
            env: self.env_with(system_dir, vars),
            ..Identity::default()
        }
    }

    /// Imports `self.src()` into `self.root.join(name)`.
    pub fn import_at(&self, name: &str) -> CheckoutRepo {
        CheckoutRepo::import(
            self.src().to_str().unwrap(),
            self.root.join(name),
            self.identity.clone(),
        )
        .unwrap()
    }

    /// Imports `self.src()` into `self.root.join(name)` and catches up its
    /// main workspace onto trunk.
    pub fn import_caught_up(&self, name: &str) -> (CheckoutRepo, Vcs) {
        let checkout = self.import_at(name);
        let main = catch_up_main(&checkout, self.identity.clone());
        (checkout, main)
    }

    pub fn open_at(&self, name: &str) -> CheckoutRepo {
        CheckoutRepo::open(self.root.join(name), self.identity.clone()).unwrap()
    }

    pub fn vcs(&self, dir: &Path) -> Vcs {
        block_on_io(Vcs::open(dir, self.identity.clone())).unwrap()
    }

    /// Runs `jj` in `dir` with this world's isolated `HOME` and `XDG_CONFIG_HOME`.
    pub fn jj(&self, jj: &Path, dir: &Path, args: &[&str]) -> String {
        jj_cli::run_isolated(jj, &self.home(), &self.config(), dir, args)
    }

    /// Loads the jj-lib [`jj_lib::workspace::Workspace`] at `main` using this
    /// world's `heiko_vcs::jj_settings`.
    pub fn jj_workspace(&self, main: &Path) -> jj_lib::workspace::Workspace {
        let settings = heiko_vcs::jj_settings(
            &self.identity,
            main,
            &main.join(".jj").join("repo"),
        )
        .unwrap();
        load_jj_workspace_with_settings(main, &settings)
    }

    /// The view's working-copy commit ids by workspace name, in `main`.
    pub fn view_wc_commits(&self, main: &Path) -> BTreeMap<String, String> {
        use jj_lib::object_id::ObjectId as _;
        let workspace = self.jj_workspace(main);
        let repo =
            pollster::block_on(workspace.repo_loader().load_at_head(None))
                .unwrap();
        repo.view()
            .wc_commit_ids()
            .iter()
            .map(|(name, id)| (name.as_str().to_owned(), id.hex()))
            .collect()
    }
}

/// Returns `git rev-parse --verify --quiet <name>` in `dir`, when present.
pub fn git_rev_parse(dir: &Path, name: &str) -> Option<String> {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", name])
        .current_dir(dir)
        .output()
        .unwrap();
    output
        .status
        .success()
        .then(|| String::from_utf8(output.stdout).unwrap().trim().to_owned())
}
