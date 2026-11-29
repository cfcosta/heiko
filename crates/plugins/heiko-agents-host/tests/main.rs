//! Every integration test of heiko-agents-host, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").

mod agents;
mod registry;
mod resources;
mod sandbox;
mod skill;
mod streams;
mod talk;

/// The built-in `heiko-agents-policy` plugin compiled once per test binary
/// (ADR 0070). Loaded on a fresh OS thread so callers inside or outside a
/// tokio runtime can share it without nesting `block_on`.
pub(crate) fn built_in_policy()
-> std::sync::Arc<dyn heiko_ui_plugin::agent_policy::AgentPolicy> {
    static POLICY: std::sync::OnceLock<
        std::sync::Arc<dyn heiko_ui_plugin::agent_policy::AgentPolicy>,
    > = std::sync::OnceLock::new();
    POLICY
        .get_or_init(|| {
            let loaded = std::thread::spawn(|| {
                heiko_testing::block_on_io(
                    heiko_luau_plugins_host::slots::StaticAgentPolicy::built_in(
                    ),
                )
                .expect("built-in heiko-agents-policy")
            })
            .join()
            .expect("policy loader thread");
            std::sync::Arc::new(loaded)
        })
        .clone()
}
