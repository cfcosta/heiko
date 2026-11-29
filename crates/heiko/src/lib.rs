//! heiko on the computer: the single composition root linking `heiko-ui`'s
//! plugin-agnostic host with every plugin's host half (ADR 0030, ADR 0069).

use std::sync::Once;

use heiko_ui_plugin::Registry;
use heiko_ui_remote::plugins;

/// Every plugin heiko-plugins lists, each with its host half.
pub fn plugins() -> Registry {
    heiko_plugins::plugins()
        .host(heiko_tools_host::ToolsHost)
        .host(heiko_vcs_host::VcsHost)
        .host(heiko_direnv::DirenvHost)
        .host(heiko_mcp_host::McpHost)
        .host(heiko_phones::PhonesHost)
        .host(heiko_decide::DecideHost)
        .host(heiko_sqlite::SqliteHost)
        .host(heiko_chatgpt::ChatGptHost)
        .host(heiko_luau_plugins_host::LuauPluginsHost)
        .host(heiko_codemode_host::CodemodeHost)
        .host(heiko_agents_host::AgentsHost)
}

/// What the app gives its plugins beside the host's own services
/// (`HostConfig::services`): the person's identity for commits, under
/// their jj config; their skills in `home`'s `~/.agents/skills`.
pub fn app_services(
    home: Option<&std::path::Path>,
) -> heiko_ui_plugin::Services {
    use heiko_ui_plugin::services::names;
    let services = heiko_ui_plugin::Services::default()
        .offer(names::IDENTITY, heiko_vcs_host::Identity::from_environment());
    match home {
        Some(home) => services.offer(
            names::SKILLS_DIR,
            heiko_ui_plugin::SkillsDir(home.join(".agents/skills")),
        ),
        None => services,
    }
}

/// Loads the Luau plugins heiko comes with: a failure means no agents, with
/// its reason, as they provide what a run cannot go without (ADR 0051).
pub fn load_built_in_plugins() -> anyhow::Result<()> {
    heiko_luau_plugins_host::built_in::load_at_start()
}

/// Installs [`plugins`] as this process's, once: before anything starts
/// a host, unless the process installed its own registry first.
pub fn install() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        if !plugins::installed() {
            plugins::install(plugins());
        }
    });
}
