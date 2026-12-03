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

use std::{path::Path, sync::Arc};

use heiko_agent::{
    agent::Agent,
    error::ToolError,
    plugin::{Plugin, PluginCtx, PluginError, PluginRun, RunPlan},
    tool::RunId,
};
use heiko_sub_agents::{ChildFuture, ChildModel, Ending, SubAgents};
use heiko_testing::{git::git, scripted::ScriptedModel};
use heiko_tools_host::{path::Root, plugin::CodingTools};
use heiko_ui_plugin::{
    RunKind,
    vcs::{self, Link, SpawnNotes, Vcs as _},
};
use heiko_vcs_host::{
    Identity,
    JjRunWorkspace,
    JjVcs,
    CheckoutRepo,
    RunWorkspace,
    VcsPlugin,
};
use tokio::sync::mpsc;

/// A run's workspace as the kernel holds it.
pub type Workspace = Arc<dyn vcs::RunWorkspace>;

/// A checkout imported from a git repository whose one commit,
/// `first`, holds `files`.
pub fn checkout_with(home: &Path, files: &[(&str, &str)]) -> CheckoutRepo {
    let src = home.join("src");
    std::fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "--quiet"]);
    for (path, text) in files {
        let path = src.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    git(&src, &["add", "."]);
    git(&src, &["commit", "--quiet", "-m", "first"]);
    heiko_vcs_host::CheckoutRepo::import(
        src.to_str().unwrap(),
        home.join("p"),
        Identity::default(),
    )
    .unwrap()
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
