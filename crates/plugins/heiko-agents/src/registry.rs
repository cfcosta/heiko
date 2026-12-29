//! Optional, explicitly installed Luau packages. An identity exists before
//! any package does. A tested revision is immutable. Activation and a
//! rejection notice are committed with the owning agent's inbox.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, OnceLock, RwLock},
    time::Duration,
};

use anyhow::ensure;
use heiko_ui_plugin::{
    agents::{AgentId, Directory},
    luau::{CompiledPackage, LuauPackages},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    AGENT,
    TestResult,
    TriggerKind,
    Version,
    clock::Clock,
    event::{Event, Kind},
    roster::Roster,
    state::Store,
};

const VERSIONS: usize = 5;
const DESCRIBE_LIMIT: Duration = Duration::from_secs(2);
pub const VERSION_TRIGGER: &str = crate::ENTRY;

mod apps;
mod package;
pub use package::Source;
use package::{Package, Passed, Revision};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Rejection {
    revision: Revision,
    summary: String,
    tests: Vec<TestResult>,
    error: String,
}

impl Rejection {
    fn version(&self) -> Version {
        Version {
            commit: self.revision.key(),
            summary: self.summary.clone(),
            tests: self.tests.clone(),
            live: false,
            error: Some(self.error.clone()),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Selection {
    active: Option<Revision>,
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
    pub kind: TriggerKind,
}

#[derive(Clone)]
pub struct Live {
    pub declared: Declared,
    pub package: Arc<dyn CompiledPackage>,
}

#[derive(Clone, Default)]
pub enum Program {
    #[default]
    None,
    Installed(Live),
    Broken(String),
}

#[derive(Clone, Default)]
pub struct Read {
    pub program: Program,
    pub versions: Vec<Version>,
}

impl Read {
    pub fn live(&self) -> Option<&Live> {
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
    app_day: std::sync::atomic::AtomicI64,
    luau: OnceLock<Arc<dyn LuauPackages>>,
    agents: RwLock<BTreeMap<AgentId, Read>>,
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
            app_day: std::sync::atomic::AtomicI64::new(i64::MIN),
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

    pub fn agents(&self) -> BTreeMap<AgentId, Read> {
        let loaded = self.0.agents.read().expect("not poisoned");
        self.0
            .roster
            .list()
            .into_iter()
            .map(|agent| {
                (agent.id, loaded.get(&agent.id).cloned().unwrap_or_default())
            })
            .collect()
    }

    pub fn live(&self, id: AgentId) -> Option<Live> {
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
            let slot = self.0.store.slot(agent.id);
            let _publishing = slot.publishing.lock().await;
            let read =
                self.reopen(agent.id).await.unwrap_or_else(|error| Read {
                    program: Program::Broken(format!("{error:#}")),
                    versions: vec![],
                });
            self.show(agent.id, read);
        }
    }

    async fn reopen(&self, id: AgentId) -> anyhow::Result<Read> {
        let selection = self
            .0
            .store
            .read(id, |kept| kept.definition.clone())
            .await?;
        let mut read = Read::default();
        if let Some(active) = selection.active {
            let source = Package::open(self, active).await?;
            let (tested, declared) = self
                .try_package(source)
                .await
                .map_err(|rejection| anyhow::anyhow!(rejection.error))?;
            let (version, live) = tested.agent(declared);
            read.program = Program::Installed(live);
            read.versions.push(version);
        }
        if let Some(rejection) = selection.rejected {
            if read.live().is_none() {
                read.program = Program::Broken(rejection.error.clone());
            }
            add_version(&mut read.versions, rejection.version());
        }
        Ok(read)
    }

    fn show(&self, id: AgentId, read: Read) {
        self.0
            .agents
            .write()
            .expect("not poisoned")
            .insert(id, read);
        (self.0.refresh)();
    }

    /// Testing a candidate holds no inbox lock. A stale candidate cannot
    /// displace a different version installed while its tests ran.
    pub async fn install(
        &self,
        id: AgentId,
        source: Source,
    ) -> anyhow::Result<Version> {
        ensure!(self.0.roster.lookup(id).is_some(), "unknown agent");
        let before = self
            .0
            .store
            .read(id, |kept| kept.definition.clone())
            .await?;
        let source = Package::new(source)?;
        let revision = source.revision();
        let tested = match self.try_package(source).await {
            Ok((package, declared)) => {
                package.save(self).await?;
                Ok(package.agent(declared))
            }
            Err(failure) => Err(failure),
        };
        // Complete publication even if the requesting UI closes.
        let registry = self.clone();
        tokio::spawn(async move {
            let slot = registry.0.store.slot(id);
            let _publishing = slot.publishing.lock().await;
            registry
                .0
                .store
                .transact(id, |kept| {
                    ensure!(
                        kept.definition == before,
                        "agent definition changed during testing"
                    );
                    match &tested {
                        Ok(_) => {
                            kept.definition = Selection {
                                active: Some(revision),
                                rejected: None,
                            }
                        }
                        Err(failure) => {
                            if kept
                                .definition
                                .rejected
                                .as_ref()
                                .map(|last| last.revision)
                                != Some(revision)
                            {
                                kept.enqueue(failure_event(
                                    &failure.version(),
                                    registry.0.clock.now(),
                                ));
                                kept.definition.rejected =
                                    Some(failure.clone());
                            }
                        }
                    }
                    Ok(())
                })
                .await?;
            let mut read = registry
                .0
                .agents
                .read()
                .expect("not poisoned")
                .get(&id)
                .cloned()
                .unwrap_or_default();
            let version = match tested {
                Ok((version, live)) => {
                    for old in &mut read.versions {
                        old.live = false;
                    }
                    read.program = Program::Installed(live);
                    version
                }
                Err(failure) => {
                    if read.live().is_none() {
                        read.program = Program::Broken(failure.error.clone());
                    }
                    failure.version()
                }
            };
            add_version(&mut read.versions, version.clone());
            registry.show(id, read);
            Ok(version)
        })
        .await?
    }

    async fn try_package(
        &self,
        source: Package<Source>,
    ) -> Result<(Package<Passed>, Declared), Rejection> {
        let compiled = source.compile(self, AGENT).await?;
        let reject = compiled.revision().reject();
        let package = &compiled.stage;
        let name = &package.manifest().name;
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
        Ok((compiled.test().await?, declared))
    }
}

impl Package<Passed> {
    fn agent(self, declared: Declared) -> (Version, Live) {
        let version = Version {
            commit: self.revision().key(),
            summary: self.stage.code.manifest().description.clone(),
            tests: self.stage.tests,
            live: true,
            error: None,
        };
        (
            version,
            Live {
                declared,
                package: self.stage.code,
            },
        )
    }
}

/// The event an agent hears when `version` of it failed: what failed,
/// so it can fix it.
fn failure_event(version: &Version, at: i64) -> Event {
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
        id: format!("version:{}", version.commit),
        at,
        data: json!({
            "commit": version.commit,
            "summary": version.summary,
            "error": version.error,
            "failing": failing,
            "live": "the version before stays live until this is fixed",
        }),
    }
}

/// `version` as the newest of `versions`, in place of the same commit
/// read before; at most [`VERSIONS`] are kept.
fn add_version(versions: &mut Vec<Version>, version: Version) {
    versions.retain(|known| known.commit != version.commit);
    versions.insert(0, version);
    versions.truncate(VERSIONS);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_keep_the_newest_few() {
        let version = |commit: &str| Version {
            commit: commit.into(),
            summary: String::new(),
            tests: Vec::new(),
            live: false,
            error: None,
        };
        let mut versions = Vec::new();
        for n in 0..7 {
            add_version(&mut versions, version(&n.to_string()));
        }
        add_version(&mut versions, version("5"));
        let commits: Vec<&str> =
            versions.iter().map(|v| v.commit.as_str()).collect();
        assert_eq!(commits, ["5", "6", "4", "3", "2"]);
    }
}
