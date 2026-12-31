//! Programs become live only after testing and committing their revision with the owning inbox.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, OnceLock, RwLock},
    time::Duration,
};

use heiko_ui_plugin::{
    agents::{
        AgentId,
        Directory,
        Identity,
        authored::{Edition, Files, Program as AgentEntry},
    },
    luau::{CompiledPackage, LuauPackages},
};
use serde::Deserialize;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::{Settings, clock::Clock, roster::Roster, state::Store};

const DESCRIBE_LIMIT: Duration = Duration::from_secs(2);

mod apps;
pub(crate) use apps::{Proposal, SharedApp, Standing};
mod program;
mod triggers;
pub(crate) use triggers::Cursors;
mod workspace;
pub(crate) use program::History;
pub use triggers::{Poll, PollSource, Resource, Rule};
pub use workspace::{WorkspaceTest, test_workspace};
mod package;
pub type Source = Files<AgentEntry>;
pub(crate) use package::Revision;
use package::{Package, Passed};

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Declared {
    #[serde(default)]
    pub triggers: Vec<Declaration>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Declaration {
    pub name: String,
    pub kind: Rule,
}

/// The functions that interpret an event and the edition that may
/// consume it travel together, including across asynchronous I/O.
pub struct Live {
    pub(crate) edition: Edition,
    revision: Revision,
    pub declared: Declared,
    pub package: Arc<dyn CompiledPackage>,
}

impl History {
    pub(crate) fn active(self) -> Option<Edition> {
        match self {
            History::Installed { version, .. } => Some(version),
            _ => None,
        }
    }
}

#[derive(Clone, Default)]
pub enum Program {
    #[default]
    None,
    /// The inbox could not be opened. Retry the selection on a later tick.
    WaitingForInbox,
    Installed(Arc<Live>),
    Broken(String),
}

impl Program {
    pub fn live(&self) -> Option<&Arc<Live>> {
        match self {
            Program::Installed(live) => Some(live),
            _ => None,
        }
    }
    pub fn error(&self) -> Option<&str> {
        match self {
            Program::Broken(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub struct Registry(Arc<Shared>);

struct Shared {
    dir: PathBuf,
    roster: Roster,
    store: Arc<Store>,
    apps: crate::state::Documents<apps::Collection>,
    luau: OnceLock<Arc<dyn LuauPackages>>,
    agents: RwLock<BTreeMap<AgentId, Arc<Program>>>,
    clock: Arc<dyn Clock>,
    refresh: Box<dyn Fn() + Send + Sync>,
}

impl Registry {
    pub fn at(
        dir: PathBuf,
        roster: Roster,
        store: Arc<Store>,
        luau: Option<Arc<dyn LuauPackages>>,
        clock: Arc<dyn Clock>,
        refresh: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let runtime = OnceLock::new();
        if let Some(luau) = luau {
            let _ = runtime.set(luau);
        }
        Self(Arc::new(Shared {
            apps: crate::state::Documents::at(dir.join("apps")),
            dir,
            roster,
            store,
            luau: runtime,
            agents: RwLock::default(),
            clock,
            refresh: Box::new(refresh),
        }))
    }

    pub fn bind_luau(&self, luau: Arc<dyn LuauPackages>) {
        let _ = self.0.luau.set(luau);
    }

    pub fn agents(&self) -> BTreeMap<AgentId, Arc<Program>> {
        let loaded = self.0.agents.read().expect("not poisoned");
        self.0.roster.collect(|profile, _| {
            (
                profile.id,
                loaded.get(&profile.id).cloned().unwrap_or_default(),
            )
        })
    }

    pub(crate) fn profiles(&self) -> Vec<(Identity, Settings, Arc<Program>)> {
        let loaded = self.0.agents.read().expect("not poisoned");
        self.0.roster.collect(|profile, settings| {
            (
                profile.clone(),
                settings.clone(),
                loaded.get(&profile.id).cloned().unwrap_or_default(),
            )
        })
    }

    pub fn live(&self, id: AgentId) -> Option<Arc<Live>> {
        self.0
            .agents
            .read()
            .expect("not poisoned")
            .get(&id)?
            .live()
            .cloned()
    }

    fn file(&self, revision: Revision) -> PathBuf {
        self.0.dir.join(format!("{}.json", revision.key()))
    }

    pub async fn restore(&self) {
        for agent in self.0.roster.list() {
            // Failures are exposed to the user through the agent's status.
            let _ = self.restore_one(agent.id).await;
        }
    }

    /// An unavailable inbox and an unusable program have different
    /// recovery paths. Only retry loading code after storage recovers.
    pub(crate) async fn ready(
        &self,
        id: AgentId,
        read: Arc<Program>,
    ) -> anyhow::Result<Arc<Program>> {
        match read.as_ref() {
            Program::WaitingForInbox => self.restore_one(id).await,
            _ => Ok(read),
        }
    }

    async fn restore_one(&self, id: AgentId) -> anyhow::Result<Arc<Program>> {
        let slot = self.0.store.slot(id);
        let _publishing = slot.publishing.lock().await;
        let selection = self
            .0
            .store
            .read(id, |kept| kept.definition)
            .await
            .inspect_err(|_| {
                // Record this under the same lock as a successful activation.
                self.0
                    .agents
                    .write()
                    .expect("not poisoned")
                    .insert(id, Arc::new(Program::WaitingForInbox));
            })?;
        let read = self
            .reopen(id, selection)
            .await
            .unwrap_or_else(|error| Program::Broken(format!("{error:#}")));
        Ok(self.show(id, read))
    }

    async fn reopen(
        &self,
        id: AgentId,
        history: History,
    ) -> anyhow::Result<Program> {
        if let History::Installed { version, code, .. } = history {
            let source = Package::open(self, code).await?;
            let tested = self.sandbox()?.program(source).await?;
            let live = tested.agent(version);
            self.0
                .store
                .transact(id, |kept| {
                    kept.configure(
                        &live.declared.triggers,
                        self.0.clock.as_ref(),
                    )
                })
                .await?;
            return Ok(Program::Installed(live));
        }
        Ok(Program::None)
    }

    fn show(&self, id: AgentId, read: Program) -> Arc<Program> {
        let read = Arc::new(read);
        self.0
            .agents
            .write()
            .expect("not poisoned")
            .insert(id, read.clone());
        (self.0.refresh)();
        read
    }

    fn sandbox(&self) -> anyhow::Result<Sandbox<'_>> {
        let luau = self
            .0
            .luau
            .get()
            .ok_or_else(|| anyhow::anyhow!("no Luau runtime bound"))?;
        Ok(Sandbox {
            luau: luau.as_ref(),
            clock: self.0.clock.as_ref(),
        })
    }
}

/// Testing needs only a compiler and a calendar. Neither application
/// state nor a grant to contact the outside world belongs here.
#[derive(Clone, Copy)]
struct Sandbox<'a> {
    luau: &'a dyn LuauPackages,
    clock: &'a dyn Clock,
}

impl Sandbox<'_> {
    async fn program(
        self,
        source: Package<Source>,
    ) -> anyhow::Result<Package<Passed<Declared>>> {
        let compiled = source.compile(self.luau).await?;
        let package = &compiled.stage;
        let name = package.entry();
        let script = "local heiko = require(\"heiko\")\n\
                  return heiko._describe_agent(require(\"agent\"))\n";
        let value = package
            .evaluate(
                name,
                script,
                Value::Null,
                DESCRIBE_LIMIT,
                CancellationToken::new(),
            )
            .await
            .map_err(anyhow::Error::msg)?;
        let declared: Declared = serde_json::from_value(value)
            .map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
        compiled.test(declared).await
    }
}

impl Package<Passed<Declared>> {
    fn agent(self, edition: Edition) -> Arc<Live> {
        Arc::new(Live {
            edition,
            revision: self.revision(),
            declared: self.stage.declared,
            package: self.stage.code,
        })
    }
}
