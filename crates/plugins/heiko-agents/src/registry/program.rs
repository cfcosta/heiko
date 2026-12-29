//! A publication is based on the exact selection the author read. No
//! inbox lock is held during compilation, testing or archive writes.

use std::sync::Arc;

use anyhow::{Context, ensure};
use heiko_ui_plugin::agents::{
    AgentId,
    Directory,
    Identity,
    apps::AppId,
    authored::{Command, Edition, Program as AgentEntry, Stamp},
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
    Registry,
    Revision,
    Rule,
    workspace::{Activation, Saved},
};
use crate::Agents;

/// Removing the first program is itself a versioned change. Otherwise
/// an author who saw the original empty slot could overwrite a revert.
#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize,
)]
pub(crate) enum History {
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

enum Change {
    Install(Arc<Live>, Activation<AgentEntry>),
    Remove,
}

struct Edit {
    registry: Registry,
    profile: Identity,
    before: History,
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
    async fn begin(registry: &Registry, id: AgentId) -> anyhow::Result<Self> {
        let profile = registry.0.roster.lookup(id).context("Unknown agent")?;
        let before = registry.0.store.read(id, |kept| kept.definition).await?;
        Ok(Self {
            registry: registry.clone(),
            profile,
            before,
        })
    }

    /// Finish a started commit even when the author closes the chat.
    async fn commit(self, change: Change) -> anyhow::Result<History> {
        let Self {
            registry,
            profile,
            before,
        } = self;
        let id = profile.id;
        let slot = registry.0.store.slot(id);
        slot.publish(async move {
            let restoring = match &change {
                Change::Install(_, Activation::Saved(draft)) => {
                    draft.read(&registry).await?;
                    false
                }
                Change::Install(_, Activation::Restore(_)) | Change::Remove => {
                    true
                }
            };
            let current =
                registry.0.roster.lookup(id).context("Unknown agent")?;
            ensure!(
                current.servers == profile.servers,
                "Agent connections changed during testing"
            );
            // A repeat of the active revision keeps watcher cursors, draft
            // bases and undo history. A missing runtime still needs repair.
            if let Change::Install(candidate, _) = &change
                && let Some(active) = registry.live(id)
                && Some(active.edition) == before.active()
                && active.revision == candidate.revision
            {
                return Ok(before);
            }
            let ((history, program), _) = registry
                .0
                .store
                .stage(id, |kept| {
                    ensure!(
                        kept.definition == before,
                        "Agent program changed during testing"
                    );
                    let (history, program) = match change {
                        Change::Install(live, _) => {
                            kept.configure(
                                &live.declared.triggers,
                                registry.0.clock.as_ref(),
                            )?;
                            let previous = match before {
                                History::Installed {
                                    code, previous, ..
                                } if code == live.revision => previous,
                                _ => before.current(),
                            };
                            (
                                History::Installed {
                                    version: live.edition,
                                    code: live.revision,
                                    previous,
                                },
                                Program::Installed(live),
                            )
                        }
                        Change::Remove => {
                            let previous = before
                                .current()
                                .context("No program to revert")?;
                            kept.cursors = Default::default();
                            (
                                History::Removed {
                                    version: Edition::fresh(),
                                    previous,
                                },
                                Program::None,
                            )
                        }
                    };
                    kept.definition = history;
                    let old = before.current();
                    let host = &registry;
                    Ok(((history, program), async move {
                        if restoring {
                            host.restore_program(id, old, history.current())
                                .await?;
                        }
                        Ok(())
                    }))
                })
                .await?;
            registry.show(id, program);
            Ok(history)
        })
        .await
    }

    fn draft(&self, stamp: Stamp) -> Activation<AgentEntry> {
        Activation::Saved(Saved::new(
            self.profile.id,
            (),
            self.before.version(),
            stamp,
        ))
    }

    async fn publish(
        self,
        agents: &Agents,
        source: Activation<AgentEntry>,
    ) -> anyhow::Result<History> {
        let package = self.prepare(agents, &source).await?;
        package.save(&self.registry).await?;
        self.commit(Change::Install(package.agent(Edition::fresh()), source))
            .await
    }

    async fn files(&self) -> anyhow::Result<Value> {
        let history = self.before;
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
        kept.definition.expect(history.version())?;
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

    /// The host checks the grants again on each actual read.
    async fn prepare(
        &self,
        agents: &Agents,
        source: &Activation<AgentEntry>,
    ) -> anyhow::Result<Package<Passed<Declared>>> {
        let package = self
            .registry
            .sandbox()?
            .program(source.package(&self.registry).await?)
            .await?;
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
                },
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
        let history = self.before;
        history.expect(Some(version))?;
        match history {
            History::New => anyhow::bail!("No program to revert"),
            History::Installed {
                previous: Some(code),
                ..
            }
            | History::Removed { previous: code, .. } => {
                self.publish(agents, Activation::Restore(code)).await
            }
            History::Installed { .. } => self.commit(Change::Remove).await,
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
            Command::Test { stamp } => {
                let stage = edit.prepare(self, &edit.draft(stamp)).await?.stage;
                let triggers: Vec<_> =
                    stage.declared.triggers.iter().map(|t| &t.name).collect();
                Ok(json!({"tests":stage.tests,"triggers":triggers}))
            }
            Command::Publish { stamp } => {
                let draft = edit.draft(stamp);
                Ok(edit.publish(self, draft).await?.summary())
            }
            Command::Revert { version } => {
                Ok(edit.revert(self, version).await?.summary())
            }
        }
    }
}
