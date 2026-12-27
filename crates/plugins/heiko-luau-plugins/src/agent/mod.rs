//! The heiko-agent plugin that runs Luau plugins in a run (ADR 0027): their
//! tools are the run's tools, and their hooks run at heiko-agent's seams.
//!
//! Every hook's answer is applied here: a block stops the call, a
//! continue keeps the run going, and the state, log lines, errors and
//! the view drawn from the new state are published as [`Record`]s. A
//! hook that fails counts as allowing or stopping; after
//! [`MAX_FAILURES`] in a run, its plugin is off for the rest of it.
//!
//! The plugins follow their versions live ([`Versions`]): before each
//! model request the run takes the versions active then, so a plugin
//! that changed, or a new one, works from that request on. Each hook and
//! tool call goes to the plugin's version of the moment, its state kept
//! by name across versions. The tools the run started with are declared
//! to the model; one that came later is reached from code mode, through
//! the plugin's tool source, so the request's tools, and the prompt
//! cache they key, stay as they were.

mod hooks;
mod mailbox;
mod reach;
mod tools;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use heiko_agent::{plugin::PluginCtx, tool::RunId};
use heiko_decide::Decider;
use serde_json::{Value, json};

use crate::{Record, mailbox::Mailbox, runtime::Loaded};

/// Failed hooks a plugin may have in a run before it is turned off.
pub const MAX_FAILURES: u32 = 3;

/// Times `before_stop` may keep a run going, each plugin, unless it
/// declares its own (`continues`).
pub const MAX_CONTINUATIONS: u32 = 3;

/// The most a plugin may declare `continues` to be.
pub const MOST_CONTINUATIONS: u32 = 20;

/// A plugin as a run gets it: loaded, with the person's settings.
#[derive(Debug, Clone)]
pub struct Active {
    pub loaded: Loaded,
    pub settings: Value,
}

impl Active {
    /// The plugin heiko comes with by `name` (`plugins/built-in.toml`), loaded
    /// as heiko loads it, with its default settings: for an agent of its
    /// own, as an evaluation's.
    pub async fn built_in(name: &str) -> Result<Self, String> {
        let loaded = crate::built_in::loaded()
            .await?
            .into_iter()
            .find(|loaded| loaded.declaration.name == name)
            .ok_or_else(|| format!("heiko comes with no plugin {name}"))?;
        let settings = loaded.declaration.default_settings();
        Ok(Self { loaded, settings })
    }
}

/// Where a run's plugins come from: the versions active for it now.
#[async_trait]
pub trait Versions: Send + Sync + 'static {
    async fn now(&self) -> Vec<Active>;
}

/// The same versions, always.
struct Fixed(Vec<Active>);

#[async_trait]
impl Versions for Fixed {
    async fn now(&self) -> Vec<Active> {
        self.0.clone()
    }
}

/// The run's Luau plugins, as one heiko-agent plugin. Build one per run.
#[derive(Clone)]
pub struct LuauPlugins(Arc<Inner>);

struct Inner {
    versions: Arc<dyn Versions>,
    /// The versions as last taken, in the order they are active.
    active: Arc<Mutex<Arc<Vec<Active>>>>,
    /// `{ kind, project, repos, repo_kind, model }`
    /// ([`crate::place::run_info`]): what `env.run` says besides the
    /// run's id and turn. `project` is its project's id, which keys each
    /// plugin's store and blobs; `repos` the repositories it works in,
    /// its home first.
    run: Value,
    /// The run's project with all its repositories, as the host has it:
    /// `env.project`, and heiko's directory for each.
    project: Option<heiko_ui_plugin::ProjectCtx>,
    actor: Option<heiko_ui_plugin::agents::AgentId>,
    issue_link: Option<heiko_ui_plugin::IssueLink>,
    decide: Option<Arc<dyn Decider>>,
    /// heiko's configuration directory, where each plugin's secrets are.
    config: Option<std::path::PathBuf>,
    /// Each plugin's store in each project (`uses.store`).
    stores: Option<Arc<crate::store::Stores>>,
    /// Each plugin's full-text search index in each project (`uses.search`).
    searches: Option<Arc<crate::search::SearchIndexes>>,
    /// The run's workspace, which `ctx.files` reads relative paths in,
    /// and where each plugin's blobs are kept (`uses.files`).
    workspace: Option<std::path::PathBuf>,
    blobs: Option<std::path::PathBuf>,
    /// The person's skills folder, as the host has it (`uses.files`'
    /// `skills`).
    skills: Option<std::path::PathBuf>,
    /// Override for the person's home folder (`~/` paths in `uses.files`).
    home: Option<std::path::PathBuf>,
    /// heiko's directory for the run's home repository, and heiko's data folder
    /// when it is not the app's (`uses.files`' `repository` and `data`,
    /// ADR 0050, gap L).
    repository: Option<std::path::PathBuf>,
    data: Option<std::path::PathBuf>,
    /// Notified when a run's plugin mutates files under `uses.writes`.
    files_changed: Option<Arc<dyn Fn() + Send + Sync>>,
    /// The commit the turn ending left, as the run's workspace told it,
    /// for `turn_end` (ADR 0050, gap L).
    commit: Mutex<Option<heiko_ui_plugin::TurnCommit>>,
    /// What carries out what a tool asked once the person allows it.
    dispatch: Option<Dispatch>,
    /// The state of each run going on, by run.
    runs: Mutex<HashMap<RunId, Arc<Mutex<RunState>>>>,
}

/// Each plugin's failed hooks in a run, by name.
type Failures = Arc<std::sync::Mutex<HashMap<String, u32>>>;

/// How often `name` failed in `failures`.
fn failures_of(failures: &Failures, name: &str) -> u32 {
    failures
        .lock()
        .expect("not poisoned")
        .get(name)
        .copied()
        .unwrap_or(0)
}

/// Counts a failure of `name` in `failures`: whether it turned it off.
fn count_failure(failures: &Failures, name: &str) -> bool {
    let mut failures = failures.lock().expect("not poisoned");
    let count = failures.entry(name.to_owned()).or_default();
    let was_off = *count >= MAX_FAILURES;
    *count += 1;
    !was_off && *count >= MAX_FAILURES
}

/// The latest published view per plugin in a run, shared between initial
/// draws and mailbox steps so empty or unchanged views are not re-written.
type LastViews = Arc<std::sync::Mutex<HashMap<String, Value>>>;

/// One run's state for every plugin, by name.
#[derive(Debug, Default)]
struct RunState {
    /// Each plugin's model as the run inherits it, for its mailbox to
    /// start from.
    models: HashMap<String, Value>,
    /// Each plugin's journal the run inherits open: a hook of it was under
    /// way when the run stopped, and its mailbox takes it again.
    journals: HashMap<String, crate::Journal>,
    /// Each plugin's mailbox (ADR 0056), with the digest of the version
    /// its actor runs.
    mailboxes: HashMap<String, (String, Arc<Mailbox>)>,
    /// Each plugin's failed hooks in this run, shared with the keep of
    /// its mailbox, which counts the views its steps fail to draw.
    failures: Failures,
    /// The last view published for each plugin in this run.
    last_views: LastViews,
    /// Shared live turn counter read by hooks and mailbox `view()` draws
    /// (ADR 0067).
    live_turn: Arc<std::sync::atomic::AtomicU32>,
}

/// What a run's tool reaches once the person allows what it asked: the
/// asks waiting for them, the registry whose actions carry it out, as
/// the person's own, and the chats those actions ask of.
#[derive(Clone)]
pub struct Dispatch {
    pub allows: crate::chats::Allows,
    /// The forms its tools ask (`heiko.ask`), waiting for the answers.
    pub forms: crate::forms::Forms,
    pub registry: crate::registry::Registry,
    pub chats: Option<Arc<dyn heiko_ui_plugin::Conversations>>,
}

impl LuauPlugins {
    /// The plugins `active`, always. `run` is `{ kind, project, repos,
    /// repo_kind, model }` ([`crate::place::run_info`]); `decide` is what
    /// plugins that use the decider ask.
    pub fn new(
        active: Vec<Active>,
        run: Value,
        decide: Option<Arc<dyn Decider>>,
    ) -> Self {
        Self(Arc::new(Inner {
            active: Arc::new(Mutex::new(Arc::new(active.clone()))),
            versions: Arc::new(Fixed(active)),
            run,
            project: None,
            actor: None,
            issue_link: None,
            decide,
            config: None,
            stores: None,
            searches: None,
            workspace: None,
            blobs: None,
            skills: None,
            home: None,
            repository: None,
            data: None,
            files_changed: None,
            commit: Default::default(),
            dispatch: None,
            runs: Mutex::default(),
        }))
    }

    pub fn with_actor(
        mut self,
        actor: Option<heiko_ui_plugin::agents::AgentId>,
    ) -> Self {
        Arc::get_mut(&mut self.0).expect("before sharing").actor = actor;
        self
    }

    pub(crate) fn with_issue_link(
        mut self,
        link: Option<heiko_ui_plugin::IssueLink>,
    ) -> Self {
        Arc::get_mut(&mut self.0)
            .expect("configured before sharing")
            .issue_link = link;
        self
    }

    /// The plugins, each with its store in the run's project.
    pub fn with_stores(mut self, stores: Arc<crate::store::Stores>) -> Self {
        Arc::get_mut(&mut self.0)
            .expect("the stores are given before the plugins are shared")
            .stores = Some(stores);
        self
    }

    /// The plugins, each with its full-text search index in the run's project.
    pub fn with_searches(
        mut self,
        searches: Arc<crate::search::SearchIndexes>,
    ) -> Self {
        Arc::get_mut(&mut self.0)
            .expect(
                "the search indexes are given before the plugins are shared",
            )
            .searches = Some(searches);
        self
    }

    /// The plugins, knowing the run's project as the host has it: its
    /// name and all its repositories (`env.project`), and heiko's
    /// directory for each, which `uses.files`' `repository` folders are
    /// reached in (ADR 0075). Without it a hook reads the project under
    /// its id, with the repositories the run works in.
    pub fn with_project(
        mut self,
        project: &heiko_ui_plugin::ProjectCtx,
    ) -> Self {
        Arc::get_mut(&mut self.0)
            .expect("the project is given before the plugins are shared")
            .project = Some(project.clone());
        self
    }

    /// The plugins, `ctx.files` reading relative paths in the run's
    /// `workspace` and keeping blobs under `blobs`.
    pub fn with_files(
        mut self,
        workspace: Option<std::path::PathBuf>,
        blobs: std::path::PathBuf,
    ) -> Self {
        let inner = Arc::get_mut(&mut self.0)
            .expect("the files are given before the plugins are shared");
        inner.workspace = workspace;
        inner.blobs = Some(blobs);
        self
    }

    /// The person's skills folder, as the host has it, for the plugins
    /// whose `uses.files` names `skills`.
    pub fn with_skills(mut self, dir: Option<std::path::PathBuf>) -> Self {
        Arc::get_mut(&mut self.0)
            .expect("the skills folder is given before the plugins are shared")
            .skills = dir;
        self
    }

    /// Override for the person's home folder (`~/` paths in `uses.files`).
    pub fn with_home(mut self, dir: Option<std::path::PathBuf>) -> Self {
        Arc::get_mut(&mut self.0)
            .expect("the home folder is given before the plugins are shared")
            .home = dir;
        self
    }

    /// The plugins, `uses.files`' `repository` being heiko's directory for
    /// the run's home repository, `repository`, and its `data` heiko's data
    /// folder at `data` when given, else the app's (ADR 0050, gap L).
    pub fn with_folders(
        mut self,
        repository: Option<std::path::PathBuf>,
        data: Option<std::path::PathBuf>,
    ) -> Self {
        let inner = Arc::get_mut(&mut self.0)
            .expect("the folders are given before the plugins are shared");
        inner.repository = repository;
        inner.data = data;
        self
    }

    /// Calls `changed` when any plugin in this run mutates files under
    /// `uses.writes`.
    pub fn with_files_changed(
        mut self,
        changed: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Arc::get_mut(&mut self.0)
            .expect("files_changed is given before the plugins are shared")
            .files_changed = Some(changed);
        self
    }

    /// Hears the commit the turn ending left, which `turn_end` is given
    /// (ADR 0050, gap L): what the run's [`heiko_ui_plugin::TurnHooks`]
    /// call, before the plugins hear the turn end.
    pub fn heard(&self, commit: &heiko_ui_plugin::TurnCommit) {
        *self.0.commit.lock().expect("not poisoned") = Some(commit.clone());
    }

    /// The plugins, their tools asking the person through `dispatch`
    /// (`heiko.allow`).
    pub fn with_dispatch(mut self, dispatch: Dispatch) -> Self {
        Arc::get_mut(&mut self.0)
            .expect("the dispatch is given before the plugins are shared")
            .dispatch = Some(dispatch);
        self
    }

    /// The plugins, their HTTP requests naming secrets kept in heiko's
    /// configuration directory `config`.
    pub fn with_config(mut self, config: std::path::PathBuf) -> Self {
        Arc::get_mut(&mut self.0)
            .expect("the directory is given before the plugins are shared")
            .config = Some(config);
        self
    }

    /// The plugins `versions` has active, as they change: taken now, and
    /// again before each model request.
    pub async fn live(
        versions: Arc<dyn Versions>,
        run: Value,
        decide: Option<Arc<dyn Decider>>,
    ) -> Self {
        let active = versions.now().await;
        Self(Arc::new(Inner {
            active: Arc::new(Mutex::new(Arc::new(active))),
            versions,
            run,
            project: None,
            actor: None,
            issue_link: None,
            decide,
            config: None,
            stores: None,
            searches: None,
            workspace: None,
            blobs: None,
            skills: None,
            home: None,
            repository: None,
            data: None,
            files_changed: None,
            commit: Default::default(),
            dispatch: None,
            runs: Mutex::default(),
        }))
    }
}

/// Whether `name` failed often enough in this run to be off.
fn is_off(failures: &Failures, name: &str) -> bool {
    failures_of(failures, name) >= MAX_FAILURES
}

/// `plugin`'s `hook` failed with `error`: the run hears it, and that it
/// is off now when this failure turned it off, whichever hook it was.
async fn failed(
    failures: &Failures,
    ctx: &PluginCtx,
    plugin: String,
    hook: String,
    error: String,
) {
    let turned_off = count_failure(failures, &plugin);
    ctx.publish(&Record::Error {
        plugin: plugin.clone(),
        hook,
        error,
    })
    .await;
    if turned_off {
        ctx.publish(&Record::Off {
            plugin,
            why: format!("{MAX_FAILURES} of its hooks failed in this run"),
        })
        .await;
    }
}

/// `{ unix, iso, weekday }` for now, in UTC, with the host's `local`
/// time (`YYYY-MM-DD HH:MM`) and its `offset` from UTC, in seconds
/// (ADR 0050, gap D).
pub fn now() -> Value {
    use heiko_clock::Clock as _;
    let clock = heiko_clock::SystemClock;
    let unix = clock.now();
    let mut now = at(unix);
    now["local"] = json!(heiko_clock::local(&clock, unix));
    now["offset"] = json!(clock.offset(unix));
    // Milliseconds too, for what keeps times finer than a second.
    now["ms"] = json!(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(unix.saturating_mul(1000), |since| since.as_millis()
                as i64)
    );
    now
}

/// `{ unix, iso, weekday }` for `unix`, in UTC.
pub fn at(unix: i64) -> Value {
    json!({
        "unix": unix,
        "iso": heiko_clock::utc_iso(unix),
        "weekday": heiko_clock::utc_weekday_name(unix),
    })
}
