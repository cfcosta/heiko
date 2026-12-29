//! Headless host composition root linking `heiko-ui`'s plugin-agnostic host
//! with every plugin's host half, without linking `rune` or desktop UI crates
//! (ADR 0030, ADR 0069).

#[cfg(feature = "testing")]
pub mod testing;

use std::sync::Once;

use heiko_ui_plugin::Registry;
use heiko_ui_state::plugins;

/// Register the computer's host implementations alongside the UI plugins.
pub fn plugins() -> Registry {
    heiko_plugins::plugins()
        .with_host(heiko_tools::ToolsUi, heiko_tools::ToolsHost)
        .with_host(heiko_vcs::ui::VcsUi, heiko_vcs::VcsHost)
        .with_host(heiko_direnv::DirenvUi, heiko_direnv::DirenvHost)
        .with_host(heiko_mcp::McpUi, heiko_mcp::McpHost)
        .with_host(heiko_phones::PhonesUi, heiko_phones::PhonesHost)
        .with_host(heiko_decide::DecideUi, heiko_decide::DecideHost)
        .with_host(heiko_store_sqlite::SqliteUi, heiko_store_sqlite::SqliteHost)
        .with_host(heiko_chatgpt::ChatGptUi, heiko_chatgpt::ChatGptHost)
        .with_host(
            heiko_openrouter::OpenRouterUi,
            heiko_openrouter::OpenRouterHost,
        )
        .with_host(
            heiko_claude_code::ClaudeCodeUi::default(),
            heiko_claude_code::ClaudeCodeHost::default(),
        )
        .with_host(
            heiko_antigravity::AntigravityUi::default(),
            heiko_antigravity::AntigravityHost::default(),
        )
        .with_host(heiko_google::GoogleUi, heiko_google::GoogleHost)
        .with_host(
            heiko_luau_plugins::LuauPluginsUi,
            heiko_luau_plugins::LuauPluginsHost,
        )
        .with_host(heiko_browser::BrowserUi, heiko_browser::BrowserHost)
        .with_host(heiko_codemode::CodemodeUi, heiko_codemode::CodemodeHost)
        .with_host(heiko_agents::AgentsUi, heiko_agents::AgentsHost)
}

/// What the app gives its plugins beside the host's own services
/// (`HostConfig::services`): the person's identity for commits, under
/// their jj config; their skills in `home`'s `~/.agents/skills`.
pub fn app_services(
    home: Option<&std::path::Path>,
) -> heiko_ui_plugin::Services {
    use heiko_ui_plugin::services::names;
    let services = heiko_ui_plugin::Services::default()
        .offer(names::IDENTITY, heiko_vcs::Identity::from_environment());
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
    heiko_luau_plugins::built_in::load_at_start()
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

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeSet,
        path::{Path, PathBuf},
    };

    fn workspace_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("crates/")
            .parent()
            .expect("workspace root")
            .to_path_buf()
    }

    fn manifest(path: &Path) -> toml::Value {
        let source = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        toml::from_str(&source)
            .unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
    }

    fn section_dependency_names(
        path: &Path,
        section: &str,
    ) -> BTreeSet<String> {
        manifest(path)[section]
            .as_table()
            .unwrap()
            .keys()
            .cloned()
            .collect()
    }

    fn plugin_manifests(root: &Path) -> impl Iterator<Item = toml::Value> {
        std::fs::read_dir(root.join("crates/plugins"))
            .unwrap()
            .map(|entry| entry.unwrap().path().join("Cargo.toml"))
            .filter(|path| path.is_file())
            .map(|path| manifest(&path))
    }

    /// Pin: `heiko-host-app` is the headless host composition root and must
    /// never depend on desktop UI / Rune crates in `[dependencies]` or
    /// `[dev-dependencies]`.
    #[test]
    fn heiko_host_app_depends_on_no_rune_or_demo() {
        let root = workspace_root();
        let forbidden: BTreeSet<String> = [
            "rune".to_owned(),
            "rune-kit".to_owned(),
            "heiko-ui-rune".to_owned(),
            "heiko-ui-kit-rune".to_owned(),
            "heiko-ui-tree-rune".to_owned(),
            "heiko-demo".to_owned(),
            "heiko".to_owned(),
        ]
        .into_iter()
        .collect();
        let manifest_path = root.join("crates/heiko-host-app/Cargo.toml");
        for section in ["dependencies", "dev-dependencies"] {
            let deps = section_dependency_names(&manifest_path, section);
            let leaked: Vec<&String> = deps.intersection(&forbidden).collect();
            assert!(
                leaked.is_empty(),
                "heiko-host-app [{section}] must not depend on Rune/demo crates: {leaked:?}"
            );
        }
    }

    /// Pin (ADR 0069): `heiko-ui` is plugin-agnostic and must not depend on
    /// any crate under `crates/plugins/` in `[dependencies]`.
    #[test]
    fn heiko_ui_depends_on_no_plugin_crates() {
        let root = workspace_root();
        let plugins: BTreeSet<_> = plugin_manifests(&root)
            .map(|p| p["package"]["name"].as_str().unwrap().to_owned())
            .collect();
        let ui_deps = section_dependency_names(
            &root.join("crates/heiko-ui/Cargo.toml"),
            "dependencies",
        );
        let leaked: Vec<&String> = ui_deps.intersection(&plugins).collect();
        assert!(
            leaked.is_empty(),
            "heiko-ui [dependencies] must not depend on plugin crates: \
             {leaked:?}"
        );
    }

    /// Pin: `heiko-ui` `[dev-dependencies]` must never re-introduce the
    /// inverted cycle on `heiko` or pull in desktop composition crates.
    #[test]
    fn heiko_ui_dev_depends_on_no_heiko_or_plugin_crates() {
        let root = workspace_root();
        let forbidden: BTreeSet<String> = [
            "heiko".to_owned(),
            "heiko-host-app".to_owned(),
            "heiko-demo".to_owned(),
            "heiko-plugins".to_owned(),
            "rune".to_owned(),
        ]
        .into_iter()
        .collect();
        let dev_deps = section_dependency_names(
            &root.join("crates/heiko-ui/Cargo.toml"),
            "dev-dependencies",
        );
        let leaked: Vec<&String> = dev_deps.intersection(&forbidden).collect();
        assert!(
            leaked.is_empty(),
            "heiko-ui [dev-dependencies] must not depend on heiko or composition \
             crates: {leaked:?}"
        );
    }

    /// Plugins may depend on shared types. Only composition enables
    /// another plugin's host implementation (ADR 0069).
    #[test]
    fn only_composition_enables_sibling_plugin_hosts() {
        let manifests: Vec<_> = plugin_manifests(&workspace_root()).collect();
        let hosts: BTreeSet<_> = manifests
            .iter()
            .filter(|p| p.get("features").and_then(|f| f.get("host")).is_some())
            .map(|p| p["package"]["name"].as_str().unwrap())
            .collect();
        assert!(hosts.contains("heiko-agents"));
        for plugin in &manifests {
            let name = plugin["package"]["name"].as_str().unwrap();
            for (alias, dep) in plugin["dependencies"].as_table().unwrap() {
                let target = dep
                    .get("package")
                    .and_then(toml::Value::as_str)
                    .unwrap_or(alias);
                if !hosts.contains(target) {
                    continue;
                }
                let forwarded = plugin
                    .get("features")
                    .and_then(toml::Value::as_table)
                    .into_iter()
                    .flat_map(|features| features.values())
                    .flat_map(|feature| feature.as_array().unwrap())
                    .filter_map(toml::Value::as_str)
                    .filter_map(|s| s.split_once('/'))
                    .filter_map(|(from, feature)| {
                        (from.trim_end_matches('?') == alias).then_some(feature)
                    });
                let explicit = dep
                    .get("features")
                    .and_then(toml::Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(toml::Value::as_str);
                assert!(
                    dep.get("default-features").and_then(toml::Value::as_bool)
                        == Some(false)
                        && !explicit
                            .chain(forwarded)
                            .any(|f| matches!(f, "host" | "default")),
                    "{name} enables the {target} host"
                );
            }
        }
    }

    /// `heiko-codemode` must run after every tool-providing plugin so
    /// `Codemode::start` renders and nests all `Direct` tools.
    #[test]
    fn codemode_is_ordered_after_all_tool_providers() {
        let registry = super::plugins();
        let order: Vec<&str> =
            registry.plugins().map(|plugin| plugin.name()).collect();
        let codemode = order
            .iter()
            .position(|&name| name == "heiko-codemode")
            .expect("heiko-codemode registered");
        for earlier in [
            "heiko-agents",
            "heiko-browser",
            "heiko-luau-plugins",
            "heiko-mcp",
            "heiko-tools",
            "heiko-vcs",
        ] {
            let pos = order
                .iter()
                .position(|&name| name == earlier)
                .unwrap_or_else(|| panic!("{earlier} registered"));
            assert!(
                pos < codemode,
                "{earlier} ({pos}) must precede heiko-codemode ({codemode}): \
                 {order:?}"
            );
        }
    }
}
