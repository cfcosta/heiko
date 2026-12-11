//! heiko on the computer: the single composition root linking `heiko-ui`'s
//! plugin-agnostic host with every plugin's host half (ADR 0030, ADR 0069).

use std::sync::Once;

use heiko_ui_plugin::Registry;
use heiko_ui_state::plugins;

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
        .host(heiko_openrouter::OpenRouterHost)
        .host(heiko_google::GoogleHost)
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
    let services = heiko_ui_plugin::Services::default().offer(
        names::IDENTITY,
        heiko_vcs_host::Identity::from_environment(),
    );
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

    fn section_dependency_names(
        manifest: &Path,
        section: &str,
    ) -> BTreeSet<String> {
        let text = std::fs::read_to_string(manifest)
            .unwrap_or_else(|e| panic!("read {}: {e}", manifest.display()));
        let parsed: toml::Value = toml::from_str(&text)
            .unwrap_or_else(|e| panic!("parse {}: {e}", manifest.display()));
        parsed
            .get(section)
            .and_then(toml::Value::as_table)
            .map(|table| table.keys().cloned().collect())
            .unwrap_or_default()
    }

    fn dependency_names(manifest: &Path) -> BTreeSet<String> {
        section_dependency_names(manifest, "dependencies")
    }

    fn plugin_crates(root: &Path) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        for entry in std::fs::read_dir(root.join("crates/plugins")).unwrap() {
            let entry = entry.unwrap();
            let manifest = entry.path().join("Cargo.toml");
            if !manifest.is_file() {
                continue;
            }
            let text = std::fs::read_to_string(&manifest).unwrap();
            let parsed: toml::Value = toml::from_str(&text).unwrap();
            if let Some(name) = parsed
                .get("package")
                .and_then(|pkg| pkg.get("name"))
                .and_then(toml::Value::as_str)
            {
                names.insert(name.to_owned());
            }
        }
        names
    }

    /// Pin (ADR 0069): `heiko-ui` is plugin-agnostic and must not depend on
    /// any crate under `crates/plugins/` in `[dependencies]`.
    #[test]
    fn heiko_ui_depends_on_no_plugin_crates() {
        let root = workspace_root();
        let plugins = plugin_crates(&root);
        let ui_deps =
            dependency_names(&root.join("crates/heiko-ui/Cargo.toml"));
        let leaked: Vec<&String> = ui_deps.intersection(&plugins).collect();
        assert!(
            leaked.is_empty(),
            "heiko-ui [dependencies] must not depend on plugin crates: \
             {leaked:?}"
        );
    }

    /// Pin: `heiko-ui` `[dev-dependencies]` must never re-introduce the
    /// inverted cycle on `heiko` or pull in concrete plugin crates / desktop
    /// composition crates. Full-stack integration tests belong in `crates/heiko/tests/`.
    #[test]
    fn heiko_ui_dev_depends_on_no_heiko_or_plugin_crates() {
        let root = workspace_root();
        let mut forbidden = plugin_crates(&root);
        forbidden.extend([
            "heiko".to_owned(),
            "heiko-demo".to_owned(),
            "heiko-plugins".to_owned(),
            "heiko-ui-rune".to_owned(),
            "rune".to_owned(),
        ]);
        let dev_deps = section_dependency_names(
            &root.join("crates/heiko-ui/Cargo.toml"),
            "dev-dependencies",
        );
        let leaked: Vec<&String> = dev_deps.intersection(&forbidden).collect();
        assert!(
            leaked.is_empty(),
            "heiko-ui [dev-dependencies] must not depend on heiko or plugin \
             crates: {leaked:?}"
        );
    }

    /// Pin (ADR 0069): no `*-host` plugin crate may depend on another
    /// `*-host` plugin crate in `[dependencies]`; cross-plugin coordination
    /// goes through `heiko-ui-plugin` service traits.
    #[test]
    fn host_plugin_crates_never_depend_on_sibling_host_plugin_crates() {
        let root = workspace_root();
        let host_crates: BTreeSet<String> = plugin_crates(&root)
            .into_iter()
            .filter(|name| name.ends_with("-host"))
            .collect();
        assert!(!host_crates.is_empty());

        let mut violations = Vec::new();
        for crate_name in &host_crates {
            let manifest = root
                .join("crates/plugins")
                .join(crate_name)
                .join("Cargo.toml");
            let deps = dependency_names(&manifest);
            for dep in deps.intersection(&host_crates) {
                violations.push(format!("{crate_name} -> {dep}"));
            }
        }
        assert!(
            violations.is_empty(),
            "host plugin crates must not depend on sibling host crates: \
             {violations:?}"
        );
    }

    /// Pin: no workspace crate may depend on `gpui` / `gpui-pre*` after the
    /// Rune migration.
    #[test]
    fn no_workspace_crate_depends_on_gpui() {
        let root = workspace_root();
        let mut violations = Vec::new();
        let mut stack = vec![root.join("crates")];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    if path.file_name().and_then(|n| n.to_str())
                        != Some("target")
                    {
                        stack.push(path);
                    }
                } else if path.file_name().and_then(|n| n.to_str())
                    == Some("Cargo.toml")
                {
                    let text = std::fs::read_to_string(&path).unwrap();
                    if text.contains("gpui-pre") || text.contains("gpui_mobile")
                    {
                        violations.push(path.display().to_string());
                    }
                }
            }
        }
        assert!(
            violations.is_empty(),
            "workspace manifests must not depend on gpui: {violations:?}"
        );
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
