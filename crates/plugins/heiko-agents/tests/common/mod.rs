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
        name: name.into(),
        purpose: String::new(),
        status: Status::Waiting,
        triggers: Vec::new(),
        versions: Vec::new(),
        used_today: 0,
        cap_today: 1_000_000,
        queued: 0,
        last: None,
        model: "gpt-6-luna".into(),
        effort: "low".into(),
        chat: None,
        secrets: Vec::new(),
        sandbox: None,
        notices: Vec::new(),
        scheduled: Vec::new(),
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

    use heiko_agents::{Agents, Settings, Trigger, env::Env, event::Message};
    use heiko_net::secrets::SecretStore;
    use heiko_ui_plugin::{Conversations, Turn, registry::HostFuture};
    use heiko_vcs::{CheckoutRepo, Identity};
    use serde_json::Value;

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
                .flat_map(|turn| Message::parse(&turn.text).unwrap().events)
                .map(|event| (event.id, event.data))
                .collect()
        }
    }

    impl Conversations for Conversation {
        fn make_repo(
            &self,
            _kind: &str,
            _name: &str,
        ) -> HostFuture<'_, anyhow::Result<()>> {
            Box::pin(async { Ok(()) })
        }

        fn chat(
            &self,
            repo: &str,
            _run: Option<&str>,
        ) -> HostFuture<'_, anyhow::Result<String>> {
            let chat = format!("chat-of-{repo}");
            Box::pin(async move { Ok(chat) })
        }

        fn running(&self, _run: &str) -> bool {
            false
        }

        fn turn(&self, turn: Turn) -> HostFuture<'_, anyhow::Result<()>> {
            self.turns.lock().unwrap().push(turn);
            Box::pin(async { Ok(()) })
        }
    }

    pub fn default_vcs() -> Option<Arc<dyn heiko_ui_plugin::vcs::Vcs>> {
        Some(Arc::new(heiko_vcs::JjVcs {
            identity: Identity::default(),
        }))
    }

    pub fn default_luau_packages()
    -> Option<Arc<dyn heiko_ui_plugin::luau::LuauPackages>> {
        Some(Arc::new(heiko_luau_plugins_host::LuauPackageRuntime))
    }

    pub fn agent_secrets(store: &SecretStore, agent: &str) -> SecretStore {
        SecretStore::of_agent(
            store.path().parent().expect("a directory"),
            agent,
        )
    }

    /// Initializes an agent's checkout repository under `home/agents/<name>`.
    pub fn init_agent_repo(home: &Path, name: &str, source: &str) {
        CheckoutRepo::init(
            home.join("agents").join(name),
            Identity::default(),
            &heiko_agents::package(name, source),
        )
        .unwrap();
    }

    /// A minimal [`Env`] double backed by [`Conversation`], a per-agent
    /// [`SecretStore`], configurable [`Settings`], and optional token usage.
    pub struct SimpleHost {
        pub conversation: Arc<Conversation>,
        pub secrets: SecretStore,
        pub settings: Settings,
        pub used: Mutex<BTreeMap<String, u64>>,
    }

    impl SimpleHost {
        /// Creates a host with default [`Settings`].
        pub fn new(config_dir: &Path) -> Arc<Self> {
            Arc::new(Self {
                conversation: Arc::default(),
                secrets: SecretStore::in_dir(config_dir),
                settings: Settings::default(),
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
                used: Mutex::default(),
            })
        }
    }

    impl Env for SimpleHost {
        fn refresh(&self) {}

        fn settings(&self, _agent: &str) -> Settings {
            self.settings.clone()
        }

        fn save_settings(
            &self,
            _agent: &str,
            _settings: Settings,
        ) -> HostFuture<'_, anyhow::Result<()>> {
            Box::pin(async { Ok(()) })
        }

        fn used_since(
            &self,
            agent: &str,
            _since: i64,
        ) -> HostFuture<'_, anyhow::Result<u64>> {
            let used = self.used.lock().unwrap().get(agent).copied();
            Box::pin(async move { Ok(used.unwrap_or(0)) })
        }

        fn conversations(&self) -> Option<Arc<dyn Conversations>> {
            Some(self.conversation.clone())
        }

        fn vcs(&self) -> Option<Arc<dyn heiko_ui_plugin::vcs::Vcs>> {
            default_vcs()
        }

        fn luau_packages(
            &self,
        ) -> Option<Arc<dyn heiko_ui_plugin::luau::LuauPackages>> {
            default_luau_packages()
        }

        fn agent_policy(
            &self,
        ) -> Option<Arc<dyn heiko_ui_plugin::agent_policy::AgentPolicy>>
        {
            Some(crate::built_in_policy())
        }

        fn secrets(&self, agent: &str) -> SecretStore {
            agent_secrets(&self.secrets, agent)
        }

        fn call_tool<'a>(
            &'a self,
            _checkout: &'a Path,
            name: &'a str,
            _args: Value,
        ) -> HostFuture<'a, Result<Value, String>> {
            let error = format!("no {name} here");
            Box::pin(async move { Err(error) })
        }

        fn fetch<'a>(
            &'a self,
            _agent: &'a str,
            _spec: Value,
        ) -> HostFuture<'a, Result<Value, String>> {
            Box::pin(async { Err("offline".into()) })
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
