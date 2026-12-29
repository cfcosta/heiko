//! A publication is based on the exact selection the author read. No
//! inbox lock is held during compilation, testing or archive writes.

use std::sync::Arc;

use anyhow::{Context, ensure};
use heiko_ui_plugin::agents::{
    AgentId,
    Directory,
    Identity,
    apps::{AppId, Target},
    authored::{Command, Edition, Program as AgentEntry},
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
    workspace::{Activation, Input},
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
    Install(Arc<Live>, Activation<AgentEntry>, Vec<Target>),
    Remove(Revision),
}

impl Change {
    async fn sync(
        self,
        registry: &Registry,
        owner: AgentId,
        before: Option<Revision>,
    ) -> anyhow::Result<()> {
        match self {
            Self::Install(_, source, _) => {
                source.commit(registry, before).await
            }
            Self::Remove(previous) => {
                registry.restore_starter(owner, previous).await
            }
        }
    }
}

struct Edit {
    registry: Registry,
    profile: Identity,
    before: History,
}

/// The only input to commit. The tested live code can never be submitted
/// with another agent's preflight or another starting history.
struct Publication {
    edit: Edit,
    change: Change,
}

impl Passed<Declared> {
    /// Testing a local poll runs its pure callback on the same snapshot
    /// shape as a scheduled observation. No connection or recipient exists.
    pub(super) async fn probe_apps<'a, F, T>(
        &'a self,
        snapshot: impl Fn(&'a AppId) -> F,
    ) -> anyhow::Result<Vec<T>>
    where
        F: Future<Output = Result<(Value, T), String>> + Send,
    {
        let mut observed = Vec::new();
        for trigger in &self.declared.triggers {
            if let Rule::Poll(poll) = &trigger.kind
                && let PollSource::App(id) = &poll.poll
            {
                let (sample, target) =
                    snapshot(id).await.map_err(anyhow::Error::msg)?;
                observed.push(target);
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
        Ok(observed)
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
}

impl Publication {
    /// Finish a started commit even when the author closes the chat.
    async fn commit(self) -> anyhow::Result<History> {
        let Self {
            edit:
                Edit {
                    registry,
                    profile,
                    before,
                },
            change,
        } = self;
        let id = profile.id;
        let slot = registry.0.store.slot(id);
        slot.publish(async move {
            // Luau has finished. Keep the observed views stable until the
            // program is durable. Always lock the program before its apps.
            let apps;
            let _stable;
            if let Change::Install(_, _, observed) = &change
                && !observed.is_empty()
            {
                apps = registry.0.apps.slot(id);
                _stable = apps.publishing.lock().await;
                registry.check_observations(id, observed).await?;
            }
            let current =
                registry.0.roster.lookup(id).context("Unknown agent")?;
            ensure!(
                current.servers == profile.servers,
                "Agent connections changed during testing"
            );
            // A repeat of the active revision keeps watcher cursors, draft
            // bases and undo history. A missing runtime still needs repair.
            if let Change::Install(candidate, ..) = &change
                && let Some(active) = registry.live(id)
                && Some(active.edition) == before.active()
                && active.revision == candidate.revision
            {
                change.sync(&registry, id, before.current()).await?;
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
                    let (history, program) = match &change {
                        Change::Install(live, ..) => {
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
                                Program::Installed(Arc::clone(live)),
                            )
                        }
                        Change::Remove(previous) => {
                            kept.cursors = Default::default();
                            (
                                History::Removed {
                                    version: Edition::fresh(),
                                    previous: *previous,
                                },
                                Program::None,
                            )
                        }
                    };
                    kept.definition = history;
                    Ok((
                        (history, program),
                        change.sync(&registry, id, before.current()),
                    ))
                })
                .await?;
            registry.show(id, program);
            Ok(history)
        })
        .await
    }
}

impl Edit {
    fn source(&self, input: Input) -> Activation<AgentEntry> {
        Activation {
            owner: self.profile.id,
            key: (),
            base: self.before.version(),
            input,
        }
    }

    async fn publish(
        self,
        agents: &Agents,
        input: Input,
    ) -> anyhow::Result<History> {
        self.installation(agents, input).await?.commit().await
    }

    async fn installation(
        self,
        agents: &Agents,
        input: Input,
    ) -> anyhow::Result<Publication> {
        let source = self.source(input);
        let (package, observed) = self.prepare(agents, &source).await?;
        package.save(&self.registry).await?;
        let change =
            Change::Install(package.agent(Edition::fresh()), source, observed);
        Ok(Publication { edit: self, change })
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
    ) -> anyhow::Result<(Package<Passed<Declared>>, Vec<Target>)> {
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
        let observed = package
            .stage
            .probe_apps(|app| self.registry.observe_app(self.profile.id, app))
            .await?;
        Ok((package, observed))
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
                self.publish(agents, Input::Archive(code)).await
            }
            History::Installed { code, .. } => {
                Publication {
                    edit: self,
                    change: Change::Remove(code),
                }
                .commit()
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
            Command::Test { stamp } => {
                let (package, _) = edit
                    .prepare(self, &edit.source(Input::Draft(stamp)))
                    .await?;
                let stage = package.stage;
                let triggers: Vec<_> =
                    stage.declared.triggers.iter().map(|t| &t.name).collect();
                Ok(json!({"tests":stage.tests,"triggers":triggers}))
            }
            Command::Publish { stamp } => {
                Ok(edit.publish(self, Input::Draft(stamp)).await?.summary())
            }
            Command::Revert { version } => {
                Ok(edit.revert(self, version).await?.summary())
            }
        }
    }
}

#[cfg(test)]
#[test]
fn program_publication_rejects_records_changed_after_probing()
-> anyhow::Result<()> {
    heiko_testing::block_on_io(async {
        use heiko_ui_plugin::agents::authored::Workspace;

        use super::apps::tests::{increment, installed};
        let home = tempfile::tempdir()?;
        let (agents, owner, target) = installed(home.path()).await?;
        let registry = agents.registry();
        std::fs::write(
            agents.roster().home(owner).unwrap().join("agent.luau"),
            r#"
        return require("heiko").agent { triggers = { watch = {
            every="15m", poll={app="counter"}, notify=function(s)
                assert(s.data.count == 0)
                return nil
            end
        } } }
    "#,
        )?;
        let read: Workspace = serde_json::from_value(json!({"op":"read"}))?;
        let mut draft = registry.workspace_command(owner, read).await?;
        let stamp = serde_json::from_value(draft["revision"]["stamp"].take())?;
        let edit = Edit::begin(registry, owner).await?;
        let install = edit.installation(&agents, Input::Draft(stamp)).await?;
        increment(registry, owner, target).await?;
        let error = install.commit().await.unwrap_err();
        assert!(error.to_string().contains("counter"), "{error:#}");
        assert!(registry.live(owner).is_none());
        assert_eq!(
            registry.0.store.snapshot(owner).await?.definition,
            History::New
        );
        assert!(
            agents
                .program_command(owner, Command::Publish { stamp })
                .await
                .is_err()
        );
        Ok(())
    })
}
