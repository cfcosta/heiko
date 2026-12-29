//! A publication is based on the exact selection the author read. No
//! inbox lock is held during compilation, testing or archive writes.

use std::sync::Arc;

use anyhow::{Context, ensure};
use heiko_ui_plugin::agents::{
    AgentId,
    Directory,
    Identity,
    apps::AppId,
    authored::{Command, Edition, ProgramEdit},
    mcp_namespace,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    Declared,
    Live,
    Package,
    Passed,
    PollSource,
    Program,
    Read,
    Registry,
    Rejection,
    Revision,
    Rule,
    Selection,
    Version,
    add_version,
    failure_event,
    rejected,
};
use crate::Agents;

/// Removing the first program is itself a versioned change. Otherwise
/// an author who saw the original empty slot could overwrite a revert.
#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize,
)]
pub(super) enum History {
    #[default]
    New,
    Installed {
        version: Edition,
        code: Revision,
        previous: Option<Revision>,
    },
    Removed {
        version: Edition,
        previous: Revision,
    },
}

impl History {
    pub(super) fn current(self) -> Option<Revision> {
        match self {
            Self::Installed { code, .. } => Some(code),
            _ => None,
        }
    }

    pub(super) fn version(self) -> Option<Edition> {
        match self {
            Self::New => None,
            Self::Installed { version, .. } | Self::Removed { version, .. } => {
                Some(version)
            }
        }
    }

    fn expect(self, base: Option<Edition>) -> anyhow::Result<()> {
        ensure!(
            self.version() == base,
            "The agent program changed. Read it again before editing."
        );
        Ok(())
    }

    fn summary(self) -> Value {
        let mut value = json!({"installed":self.current().is_some()});
        if let Some(version) = self.version() {
            value["version"] = json!(version);
        }
        value
    }
}

/// One transition produces both the durable selection and the runtime
/// state. An activation cannot point at a different package on disk.
pub(super) enum Change {
    Install(Arc<Live>),
    Remove {
        version: Edition,
        previous: Revision,
    },
    Reject(Rejection),
}

impl Change {
    fn select(&self, before: History) -> Selection {
        let history = match self {
            Self::Install(live) => {
                let previous = match before {
                    History::Installed { code, previous, .. }
                        if code == live.revision =>
                    {
                        previous
                    }
                    history => history.current(),
                };
                History::Installed {
                    version: live.edition,
                    code: live.revision,
                    previous,
                }
            }
            Self::Remove { version, previous } => History::Removed {
                version: *version,
                previous: *previous,
            },
            Self::Reject(failure) => {
                return Selection {
                    history: before,
                    rejected: Some(failure.clone()),
                };
            }
        };
        Selection {
            history,
            rejected: None,
        }
    }

    pub(super) fn apply(self, read: &mut Read) {
        let next = match self {
            Self::Reject(failure) => {
                if read.live().is_none() {
                    read.program = Program::Broken(failure.error.clone());
                }
                add_version(&mut read.versions, failure.version());
                return;
            }
            Self::Install(live) => Program::Installed(live),
            Self::Remove { .. } => Program::None,
        };
        for old in &mut read.versions {
            old.retire();
        }
        if let Program::Installed(live) = &next {
            add_version(&mut read.versions, live.version());
        }
        read.program = next;
    }
}

pub(super) struct Edit {
    registry: Registry,
    profile: Identity,
    before: Selection,
}

impl Passed<Declared> {
    /// Testing a local poll runs its pure callback on the same snapshot
    /// shape as a scheduled observation. No connection or recipient exists.
    pub(super) async fn probe_apps<'a, F>(
        &'a self,
        snapshot: impl Fn(&'a AppId) -> F,
    ) -> anyhow::Result<()>
    where
        F: Future<Output = Result<Value, String>> + Send,
    {
        for trigger in &self.declared.triggers {
            if let Rule::Poll(poll) = &trigger.kind
                && let PollSource::App(id) = &poll.poll
            {
                let sample = snapshot(id).await.map_err(anyhow::Error::msg)?;
                poll.probe(self.code.as_ref(), &trigger.name, sample)
                    .await
                    .map_err(anyhow::Error::msg)
                    .with_context(|| {
                        format!(
                            "Trigger '{}' could not read app '{}'",
                            trigger.name,
                            id.as_str()
                        )
                    })?;
            }
        }
        Ok(())
    }
}

impl Edit {
    pub(super) async fn begin(
        registry: &Registry,
        id: AgentId,
    ) -> anyhow::Result<Self> {
        let profile = registry.0.roster.lookup(id).context("Unknown agent")?;
        let before = registry
            .0
            .store
            .read(id, |kept| kept.definition.clone())
            .await?;
        Ok(Self {
            registry: registry.clone(),
            profile,
            before,
        })
    }

    /// Finish a started commit even when the author closes the chat.
    async fn commit(self, change: Change) -> anyhow::Result<History> {
        let after = change.select(self.before.history);
        let history = after.history;
        let Self {
            registry,
            profile,
            before,
        } = self;
        let id = profile.id;
        let slot = registry.0.store.slot(id);
        slot.publish(async move {
            // A repeat of the active revision keeps watcher cursors, draft
            // bases and undo history. A missing runtime still needs repair.
            if let Change::Install(candidate) = &change
                && before.rejected.is_none()
                && let Some(active) = registry.live(id)
                && Some(active.edition) == before.active()
                && active.revision == candidate.revision
            {
                return Ok(before.history);
            }
            registry
                .0
                .store
                .stage(id, |kept| {
                    ensure!(
                        kept.definition == before,
                        "Agent program changed during testing"
                    );
                    match &change {
                        Change::Install(live) => kept.configure(
                            &live.declared.triggers,
                            registry.0.clock.as_ref(),
                        )?,
                        Change::Remove { .. } => {
                            kept.cursors = Default::default()
                        }
                        Change::Reject(_) => {}
                    }
                    if let Change::Reject(failure) = &change
                        && before.rejected.as_ref().map(|last| last.revision)
                            != Some(failure.revision)
                    {
                        kept.enqueue(failure_event(
                            failure,
                            registry.0.clock.now(),
                        ));
                    }
                    kept.definition = after;
                    let old = before.history.current();
                    let host = &registry;
                    Ok(((), async move {
                        if old != history.current() {
                            host.sync_program(id, old, history.current())
                                .await?;
                        }
                        Ok(())
                    }))
                })
                .await?;
            let mut read = registry
                .0
                .agents
                .read()
                .expect("not poisoned")
                .get(&id)
                .map(|read| read.as_ref().clone())
                .unwrap_or_default();
            change.apply(&mut read);
            registry.show(id, read);
            Ok(history)
        })
        .await
    }

    pub(super) async fn reject(
        self,
        failure: Rejection,
    ) -> anyhow::Result<Version> {
        let version = failure.version();
        self.commit(Change::Reject(failure)).await?;
        Ok(version)
    }

    pub(super) async fn publish(
        self,
        package: Package<Passed<Declared>>,
    ) -> anyhow::Result<(History, Version)> {
        package.save(&self.registry).await?;
        let live = package.agent(Edition::fresh());
        let version = live.version();
        let history = self.commit(Change::Install(live)).await?;
        Ok((history, version))
    }

    async fn files(&self) -> anyhow::Result<Value> {
        let history = self.before.history;
        let mut view = history.summary();
        view["files"] = if let Some(code) = history.current() {
            json!(
                Package::<super::Source>::open(&self.registry, code)
                    .await?
                    .stage
            )
        } else {
            json!({(crate::ENTRY):crate::roster::STARTER})
        };
        view["servers"] = json!(self.profile.servers);
        let id = self.profile.id;
        let kept = self.registry.0.store.snapshot(id).await?;
        kept.definition.history.expect(history.version())?;
        let mut polls = std::collections::BTreeMap::new();
        if let Some(live) = self.registry.live(id)
            && Some(live.edition) == self.before.active()
        {
            for trigger in &live.declared.triggers {
                if let Rule::Poll(poll) = &trigger.kind {
                    polls.insert(
                        trigger.name.clone(),
                        poll.status(kept.cursors.polls.get(&trigger.name)),
                    );
                }
            }
        }
        view["polls"] = json!(polls);
        Ok(view)
    }

    /// Check grants only for agent-authored changes. The host checks
    /// them again on each actual read, including after a restart.
    async fn prepare(
        &self,
        agents: &Agents,
        package: Package<super::Source>,
    ) -> anyhow::Result<Package<Passed<Declared>>> {
        let package = self
            .registry
            .sandbox()?
            .program(package)
            .await
            .map_err(rejected)?;
        let mut github = Vec::new();
        for trigger in &package.stage.declared.triggers {
            let allowed = match &trigger.kind {
                Rule::Schedule(_) | Rule::Command { .. } | Rule::Message => {
                    true
                }
                Rule::Mcp(resource) => {
                    self.profile.servers.contains(&resource.server)
                }
                Rule::Poll(poll) => match &poll.poll {
                    PollSource::App(_) => true,
                    PollSource::Github(read) => {
                        github.push(&read.repo);
                        continue;
                    }
                    PollSource::Tool { name, .. } => {
                        self.profile.servers.iter().any(|server| {
                            name.strip_prefix(&mcp_namespace(server))
                                .is_some_and(|suffix| suffix.starts_with("__"))
                        })
                    }
                    PollSource::Http(_) => false,
                },
                Rule::Stream(_) => false,
            };
            ensure!(
                allowed,
                "No granted connection for trigger '{}'. Use a server returned by program_read.",
                trigger.name
            );
        }
        if !github.is_empty() {
            let granted =
                agents.github_host()?.github_access(self.profile.id).await?;
            for repo in github {
                ensure!(
                    granted.contains(repo),
                    "No GitHub read grant for {repo}. Ask the person to turn on Read GitHub in Agent settings → Repositories."
                );
            }
        }
        package
            .stage
            .probe_apps(|app| self.registry.poll_app(self.profile.id, app))
            .await?;
        Ok(package)
    }

    async fn revert(
        self,
        agents: &Agents,
        version: Edition,
    ) -> anyhow::Result<History> {
        let history = self.before.history;
        history.expect(Some(version))?;
        match history {
            History::New => anyhow::bail!("No program to revert"),
            History::Installed {
                previous: Some(code),
                ..
            }
            | History::Removed { previous: code, .. } => {
                let source = Package::open(&self.registry, code).await?;
                let passed = self.prepare(agents, source).await?;
                self.publish(passed).await.map(|(history, _)| history)
            }
            History::Installed { code, .. } => {
                self.commit(Change::Remove {
                    version: Edition::fresh(),
                    previous: code,
                })
                .await
            }
        }
    }
}

impl Agents {
    pub(crate) async fn program_command(
        &self,
        id: AgentId,
        command: Command,
    ) -> anyhow::Result<Value> {
        let edit = Edit::begin(self.registry(), id).await?;
        match command {
            Command::Read {} => edit.files().await,
            Command::Test(ProgramEdit { base, files }) => {
                if base.is_some() {
                    edit.before.history.expect(base)?;
                }
                let stage =
                    edit.prepare(self, Package::new(files)?).await?.stage;
                let triggers: Vec<_> =
                    stage.declared.triggers.iter().map(|t| &t.name).collect();
                Ok(json!({"tests":stage.tests,"triggers":triggers}))
            }
            Command::Publish(ProgramEdit { base, files }) => {
                edit.before.history.expect(base)?;
                let package = edit.prepare(self, Package::new(files)?).await?;
                Ok(edit.publish(package).await?.0.summary())
            }
            Command::Revert { version } => {
                Ok(edit.revert(self, version).await?.summary())
            }
        }
    }
}
