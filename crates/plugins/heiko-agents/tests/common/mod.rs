//! Shared fixtures, stub agents, and mock host implementations for
//! `heiko-agents` integration tests.

#![allow(dead_code)]
#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use heiko_agents::{Agent, Status};

/// An [`Agent`] populated with standard test defaults.
pub fn stub_agent(name: &str) -> Agent {
    Agent {
        id: heiko_agents::AgentId::allocate(),
        name: name.into(),
        purpose: String::new(),
        status: Status::Waiting,
        triggers: Vec::new(),
        used_today: 0,
        grant: heiko_agents::DailyGrant {
            since: 0,
            tokens: 0,
        },
        queued: 0,
        last: None,
        settings: heiko_agents::Settings {
            model: Some("gpt-6-luna".into()),
            ..heiko_agents::Settings::default()
        },
        chat: None,
        secrets: Default::default(),
        sandbox: None,
        notices: Vec::new(),
        scheduled: Vec::new(),
        apps: Vec::new(),
    }
}

#[cfg(feature = "host")]
mod host {
    use std::{
        collections::BTreeMap,
        path::Path,
        sync::{Arc, Mutex},
        time::Duration,
    };

    use heiko_agents::{Agents, Settings, Trigger, env::Env};
    use heiko_net::secrets::SecretStore;
    use heiko_ui_plugin::{Conversations, Turn, registry::HostFuture};
    use serde_json::Value;

    use crate::message::Message;

    /// 2026-10-12T08:00:00Z, a Monday, in UTC.
    pub const MONDAY_EIGHT: i64 = 1_791_792_000;

    /// A [`Conversations`] double that records every turn it receives.
    #[derive(Default)]
    pub struct Conversation {
        pub turns: Mutex<Vec<Turn>>,
    }

    impl Conversation {
        /// The events every turn heard so far, by `(id, data)`.
        pub fn heard_ids(&self) -> Vec<(String, String)> {
            self.turns
                .lock()
                .unwrap()
                .iter()
                .flat_map(|turn| {
                    Message::parse(&turn.input.text).unwrap().events
                })
                .map(|event| (event.id, event.data))
                .collect()
        }
    }

    impl Conversations for Conversation {
        fn chat(
            &self,
            repo: heiko_agents::AgentId,
            _run: Option<&str>,
        ) -> HostFuture<'_, anyhow::Result<String>> {
            let chat = format!("chat-of-{repo}");
            Box::pin(async move { Ok(chat) })
        }

        fn running(&self, _run: &str) -> bool {
            false
        }

        fn received<'a>(
            &'a self,
            agent: heiko_agents::AgentId,
            run: &'a str,
            request: heiko_ui_plugin::host::RequestId,
        ) -> HostFuture<'a, anyhow::Result<bool>> {
            let received = self.turns.lock().unwrap().iter().any(|t| {
                t.actor.id == agent && t.run == run && t.request == request
            });
            Box::pin(async move { Ok(received) })
        }

        fn turn(
            &self,
            turn: Turn,
        ) -> HostFuture<'_, anyhow::Result<heiko_ui_plugin::Waking>> {
            self.turns.lock().unwrap().push(turn);
            Box::pin(async { Ok(heiko_ui_plugin::Waking::Started) })
        }
    }

    pub fn default_luau_packages()
    -> Option<Arc<dyn heiko_ui_plugin::luau::LuauPackages>> {
        Some(Arc::new(heiko_luau_plugins::LuauPackageRuntime))
    }

    pub fn agent_secrets(
        store: &SecretStore,
        agent: heiko_ui_plugin::agents::AgentId,
    ) -> SecretStore {
        SecretStore::of_agent(
            store.path().parent().expect("a directory"),
            agent,
        )
    }

    pub async fn register(
        agents: &Agents,
        name: &str,
        source: &str,
        settings: Settings,
    ) -> heiko_agents::AgentId {
        register_with(agents, name, source, settings, "github").await
    }

    pub async fn register_with(
        agents: &Agents,
        name: &str,
        source: &str,
        settings: Settings,
        server: &str,
    ) -> heiko_agents::AgentId {
        let id = agents
            .roster()
            .create(
                heiko_agents::AgentName::try_from(name.to_owned()).unwrap(),
                heiko_agents::Purpose::try_from(format!("Help {name}"))
                    .unwrap(),
                [server.into()].into(),
                settings,
            )
            .await
            .unwrap()
            .id;
        publish(agents, id, crate::common::program(source))
            .await
            .unwrap();
        id
    }

    pub async fn publish(
        agents: &Agents,
        id: heiko_agents::AgentId,
        files: heiko_agents::registry::Source,
    ) -> anyhow::Result<()> {
        use heiko_ui_plugin::agents::{
            Actor,
            AgentsControl,
            Command,
            authored::{Command as Program, Edit, ProgramEdit, Workspace},
        };
        let client = agents.downgrade();
        let actor = Actor::direct(id);
        let current = client
            .call(actor, Command::Workspace(Workspace::Program(Edit::Read)))
            .await
            .map_err(anyhow::Error::msg)?;
        let base = serde_json::from_value(current["change"]["base"].clone())?;
        client
            .call(
                actor,
                Command::Program(Program::Publish(ProgramEdit { base, files })),
            )
            .await
            .map_err(anyhow::Error::msg)?;
        Ok(())
    }

    pub struct SimpleHost {
        pub conversation: Arc<Conversation>,
        pub secrets: SecretStore,
        pub settings: Settings,
        pub tracker: std::sync::OnceLock<
            Arc<dyn heiko_ui_plugin::agents::work::Tracker>,
        >,
        pub used: Mutex<BTreeMap<heiko_agents::AgentId, u64>>,
    }

    impl SimpleHost {
        /// Creates a host with default [`Settings`].
        pub fn new(config_dir: &Path) -> Arc<Self> {
            Arc::new(Self {
                conversation: Arc::default(),
                secrets: SecretStore::in_dir(config_dir),
                settings: Settings::default(),
                tracker: Default::default(),
                used: Mutex::default(),
            })
        }

        /// Creates a host with `window_secs = 0` so every event goes to a turn
        /// at the next tick.
        pub fn immediate(config_dir: &Path) -> Arc<Self> {
            Arc::new(Self {
                conversation: Arc::default(),
                secrets: SecretStore::in_dir(config_dir),
                settings: Settings {
                    window_secs: 0,
                    ..Settings::default()
                },
                tracker: Default::default(),
                used: Mutex::default(),
            })
        }
    }

    impl Env for SimpleHost {
        fn tracker(
            &self,
        ) -> Option<&dyn heiko_ui_plugin::agents::work::Tracker> {
            self.tracker.get().map(AsRef::as_ref)
        }
        fn refresh(&self) {}

        fn used_since(
            &self,
            agent: heiko_agents::AgentId,
            _since: i64,
        ) -> HostFuture<'_, anyhow::Result<u64>> {
            let used = self.used.lock().unwrap().get(&agent).copied();
            Box::pin(async move { Ok(used.unwrap_or(0)) })
        }

        fn conversations(&self) -> Option<Arc<dyn Conversations>> {
            Some(self.conversation.clone())
        }

        fn luau_packages(
            &self,
        ) -> Option<Arc<dyn heiko_ui_plugin::luau::LuauPackages>> {
            default_luau_packages()
        }

        fn secrets(
            &self,
            agent: heiko_ui_plugin::agents::AgentId,
        ) -> SecretStore {
            agent_secrets(&self.secrets, agent)
        }

        fn call_tool<'a>(
            &'a self,
            _access: &'a heiko_ui_plugin::agents::ServerAccess,
            name: &'a str,
            _args: Value,
        ) -> HostFuture<'a, Result<Value, String>> {
            let error = format!("no {name} here");
            Box::pin(async move { Err(error) })
        }
    }

    /// Finds trigger `name` on the first agent in `agents`'s overview.
    pub async fn find_trigger(agents: &Agents, name: &str) -> Option<Trigger> {
        agents.overview().await.agents[0]
            .triggers
            .iter()
            .find(|trigger| trigger.name == name)
            .cloned()
    }

    /// Ticks `agents` until `done` holds, for at most ten seconds.
    pub async fn tick_until<F: Future<Output = bool>>(
        agents: &Agents,
        conversation: &Conversation,
        what: &str,
        mut done: impl FnMut() -> F,
    ) {
        for _ in 0..500 {
            agents.tick().await;
            if done().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("never: {what}; heard {:?}", conversation.heard_ids());
    }
}

#[cfg(feature = "host")]
pub use host::*;

#[cfg(feature = "host")]
pub fn issue_tracker(
    home: &std::path::Path,
) -> heiko_luau_plugins::registry::Registry {
    use heiko_luau_plugins::{
        built_in,
        names::ISSUES,
        registry::Registry,
        runtime::load,
    };
    use heiko_testing::block_on_io;
    let loaded =
        block_on_io(load(ISSUES, built_in::files(ISSUES).unwrap())).unwrap();
    let registry = Registry::at(
        home.join("plugins"),
        home.join("disabled"),
        || {},
        heiko_luau_plugins::registry::Setup {
            built_in: vec![loaded],
            ..Default::default()
        },
    );
    block_on_io(registry.load_built_in());
    registry
}

#[cfg(feature = "host")]
pub fn program(source: &str) -> heiko_agents::registry::Source {
    std::collections::BTreeMap::from([(
        heiko_agents::ENTRY.to_owned(),
        source.to_owned(),
    )])
    .try_into()
    .unwrap()
}
