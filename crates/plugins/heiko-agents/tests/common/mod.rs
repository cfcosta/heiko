//! Shared fixtures, stub agents, and mock host implementations for
//! `heiko-agents` integration tests.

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
mod host;
#[cfg(feature = "host")]
mod program {
    use heiko_agents::{Agents, Settings};
    /// 2026-10-12T08:00:00Z, a Monday, in UTC.
    pub const MONDAY_EIGHT: i64 = 1_791_792_000;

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
}
#[cfg(feature = "host")]
pub use host::*;
#[cfg(feature = "host")]
pub use program::*;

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
