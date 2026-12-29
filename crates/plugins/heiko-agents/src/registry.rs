//! Optional, explicitly installed Luau packages. An identity exists before
//! any package does. A tested revision is immutable. Activation and a
//! rejection notice are committed with the owning agent's inbox.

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
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    Settings,
    TestResult,
    Version,
    VersionState,
    clock::Clock,
    event::{Event, Kind},
    roster::Roster,
    state::Store,
};

const VERSIONS: usize = 5;
const DESCRIBE_LIMIT: Duration = Duration::from_secs(2);
pub const VERSION_TRIGGER: &str = crate::ENTRY;

mod apps;
pub(crate) use apps::{Proposal, SharedApp};
mod program;
mod triggers;
pub(crate) use triggers::Cursors;
mod workspace;
use program::{Change, Edit, History};
pub use triggers::{Poll, PollSource, Resource, Rule, Stream, StreamVia};
pub use workspace::{WorkspaceTest, test_workspace};
mod package;
pub type Source = Files<AgentEntry>;
use package::{Package, Passed, Revision};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Rejection {
    revision: Revision,
    summary: String,
    tests: Vec<TestResult>,
    error: String,
}

fn rejected(failure: Rejection) -> anyhow::Error {
    let test = failure.tests.iter().find(|t| !t.passed);
    match test {
        Some(t) => anyhow::anyhow!(
            "{}: {}: {}",
            failure.error,
            t.name,
            t.error.as_deref().unwrap_or("test failed")
        ),
        None => anyhow::Error::msg(failure.error),
    }
}

impl Rejection {
    fn version(&self) -> Version {
        Version {
            revision: self.revision.key(),
            summary: self.summary.clone(),
            tests: self.tests.clone(),
            state: VersionState::Rejected {
                error: self.error.clone(),
            },
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Selection {
    history: History,
    rejected: Option<Rejection>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Declared {
    #[serde(default)]
    pub triggers: Vec<Declaration>,
    #[serde(default)]
    pub secrets: std::collections::BTreeSet<crate::SecretName>,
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
    tests: Vec<TestResult>,
    pub declared: Declared,
    pub package: Arc<dyn CompiledPackage>,
}

impl Live {
    fn version(&self) -> Version {
        Version {
            revision: self.revision.key(),
            summary: if self.declared.triggers.is_empty() {
                "No automatic wake-ups".to_owned()
            } else {
                self.declared
                    .triggers
                    .iter()
                    .map(|trigger| trigger.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            },
            tests: self.tests.clone(),
            state: VersionState::Active,
        }
    }
}

impl Selection {
    pub(crate) fn active(&self) -> Option<Edition> {
        match self.history {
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

#[derive(Clone, Default)]
pub struct Read {
    pub program: Program,
    pub versions: Vec<Version>,
}

impl Read {
    pub fn live(&self) -> Option<&Arc<Live>> {
        match &self.program {
            Program::Installed(live) => Some(live),
            _ => None,
        }
    }
    pub fn error(&self) -> Option<&str> {
        match &self.program {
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
    agents: RwLock<BTreeMap<AgentId, Arc<Read>>>,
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

    pub fn agents(&self) -> BTreeMap<AgentId, Arc<Read>> {
        let loaded = self.0.agents.read().expect("not poisoned");
        self.0.roster.collect(|profile, _| {
            (
                profile.id,
                loaded.get(&profile.id).cloned().unwrap_or_default(),
            )
        })
    }

    pub(crate) fn profiles(&self) -> Vec<(Identity, Settings, Arc<Read>)> {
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
        read: Arc<Read>,
    ) -> anyhow::Result<Arc<Read>> {
        match read.program {
            Program::WaitingForInbox => self.restore_one(id).await,
            _ => Ok(read),
        }
    }

    async fn restore_one(&self, id: AgentId) -> anyhow::Result<Arc<Read>> {
        let slot = self.0.store.slot(id);
        let _publishing = slot.publishing.lock().await;
        let selection = self
            .0
            .store
            .read(id, |kept| kept.definition.clone())
            .await
            .inspect_err(|_| {
                // Record this under the same lock as a successful activation.
                self.0.agents.write().expect("not poisoned").insert(
                    id,
                    Arc::new(Read {
                        program: Program::WaitingForInbox,
                        versions: vec![],
                    }),
                );
            })?;
        let read =
            self.reopen(id, selection)
                .await
                .unwrap_or_else(|error| Read {
                    program: Program::Broken(format!("{error:#}")),
                    versions: vec![],
                });
        Ok(self.show(id, read))
    }

    async fn reopen(
        &self,
        id: AgentId,
        selection: Selection,
    ) -> anyhow::Result<Read> {
        let mut read = Read::default();
        if let History::Installed { version, code, .. } = selection.history {
            let source = Package::open(self, code).await?;
            let tested = self
                .sandbox()?
                .program(source)
                .await
                .map_err(|rejection| anyhow::anyhow!(rejection.error))?;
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
            Change::Install(live).apply(&mut read);
        }
        if let Some(rejection) = selection.rejected {
            Change::Reject(rejection).apply(&mut read);
        }
        Ok(read)
    }

    fn show(&self, id: AgentId, read: Read) -> Arc<Read> {
        let read = Arc::new(read);
        self.0
            .agents
            .write()
            .expect("not poisoned")
            .insert(id, read.clone());
        (self.0.refresh)();
        read
    }

    /// An explicit host installation may declare network sources. The
    /// agent-facing command starts with the grants on its own profile.
    pub async fn install(
        &self,
        id: AgentId,
        source: Source,
    ) -> anyhow::Result<Version> {
        let edit = Edit::begin(self, id).await?;
        match self.sandbox()?.program(Package::new(source)?).await {
            Ok(package) => {
                edit.publish(package).await.map(|(_, version)| version)
            }
            Err(failure) => edit.reject(failure).await,
        }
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
    ) -> Result<Package<Passed<Declared>>, Rejection> {
        let compiled = source.compile(self.luau).await?;
        let reject = compiled.revision().reject();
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
            .map_err(reject)?;
        let declared: Declared = serde_json::from_value(value)
            .map_err(|e| reject(format!("{}: {e}", package.entry())))?;
        compiled.test(declared).await
    }
}

impl Package<Passed<Declared>> {
    fn agent(self, edition: Edition) -> Arc<Live> {
        Arc::new(Live {
            edition,
            revision: self.revision(),
            tests: self.stage.tests,
            declared: self.stage.declared,
            package: self.stage.code,
        })
    }
}

fn failure_event(version: &Rejection, at: i64) -> Event {
    let failing: Vec<_> = version
        .tests
        .iter()
        .filter(|test| !test.passed)
        .map(|test| {
            json!({
                "file": format!("tests/{}.luau", test.file),
                "case": test.name,
                "error": test.error,
            })
        })
        .collect();
    Event {
        trigger: VERSION_TRIGGER.to_owned(),
        kind: Kind::Version,
        id: format!("version:{}", version.revision.key()),
        at,
        data: json!({
            "revision": version.revision.key(),
            "summary": version.summary,
            "error": version.error,
            "failing": failing,
        }),
    }
}

/// `version` as the newest of `versions`, in place of the same revision
/// read before; at most [`VERSIONS`] are kept.
fn add_version(versions: &mut Vec<Version>, version: Version) {
    versions.retain(|known| known.revision != version.revision);
    versions.insert(0, version);
    versions.truncate(VERSIONS);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_keep_the_newest_few() {
        let version = |key: &str| Version {
            revision: key.into(),
            summary: String::new(),
            tests: Vec::new(),
            state: VersionState::Previous,
        };
        let mut versions = Vec::new();
        for n in 0..7 {
            add_version(&mut versions, version(&n.to_string()));
        }
        add_version(&mut versions, version("5"));
        let revisions: Vec<&str> =
            versions.iter().map(|v| v.revision.as_str()).collect();
        assert_eq!(revisions, ["5", "6", "4", "3", "2"]);
    }
}
