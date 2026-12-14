//! The kernel test (ADR 0045, step 12): no source of the UI kernel,
//! remote transport, state, kit, or Rune shell crates (their tests apart)
//! names a plugin. What still does is listed here, each with why, and the
//! list only shrinks: a name not on it fails, and so does one on it that
//! the source no longer has.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

/// Where a plugin may still be named, and why. `*` is every plugin.
const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "heiko-ui/src/hosted.rs",
        "*",
        "the host halves heiko-ui gives the plugins: the app's composition, \
         as heiko-plugins is the interface's",
    ),
    (
        "heiko-ui-kit-rune/src/assets.rs",
        "heiko_goal",
        "built-in SVG icon lookup table maps plugin names to vector assets",
    ),
    (
        "heiko-ui-kit-rune/src/assets.rs",
        "heiko_memory",
        "built-in SVG icon lookup table maps plugin names to vector assets",
    ),
    (
        "heiko-ui-rune/src/bridge.rs",
        "heiko_luau_plugins",
        "bridge projects the Luau plugin overview from heiko-luau-plugins",
    ),
    (
        "heiko-ui-rune/src/issue_controls.rs",
        "heiko_luau_plugins",
        "issue controls dispatch Luau issue actions via heiko-luau-plugins",
    ),
    (
        "heiko-ui-rune/src/shell/agent_form.rs",
        "heiko_agents",
        "agent creation form targets the heiko-agents plugin",
    ),
    (
        "heiko-ui-rune/src/shell/agent_form/server_picker.rs",
        "heiko_mcp",
        "agent form server picker reads configured servers from heiko-mcp",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/beads_page.rs",
        "heiko_issues",
        "Luau root beads page projects issues from heiko-issues",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/beads_page.rs",
        "heiko_luau_plugins",
        "Luau root beads page bridges heiko-luau-plugins issue pages",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/chatgpt_account.rs",
        "heiko_chatgpt",
        "Luau root ChatGPT account adapter binds heiko-chatgpt settings",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/codemode_decisions.rs",
        "heiko_codemode",
        "Luau root codemode decisions adapter binds heiko-codemode state",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/direnv_contributions.rs",
        "heiko_direnv",
        "Luau root direnv contributions adapter binds heiko-direnv state",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/google_account.rs",
        "heiko_google",
        "Luau root Google account adapter binds heiko-google settings",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/inbox_list.rs",
        "heiko_direnv",
        "Luau root inbox list projects pending direnv approvals",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/issue_detail.rs",
        "heiko_luau_plugins",
        "Luau root issue detail dispatches actions via heiko-luau-plugins",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/mcp_actions.rs",
        "heiko_mcp",
        "Luau root MCP actions adapter binds heiko-mcp server controls",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/mcp_editor.rs",
        "heiko_mcp",
        "Luau root MCP editor adapter saves settings to heiko-mcp",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/mirrors.rs",
        "heiko_agents",
        "shared Luau root mirrors read heiko-agents catalog data",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/new_run.rs",
        "heiko_luau_plugins",
        "Luau root new-run screen integrates heiko-luau-plugins",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/new_run.rs",
        "heiko_plan",
        "Luau root new-run screen integrates heiko-plan",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/openrouter_account.rs",
        "heiko_openrouter",
        "Luau root OpenRouter account adapter binds heiko-openrouter settings",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/outputs_destination.rs",
        "heiko_outputs",
        "Luau root outputs destination adapter binds heiko-outputs",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/outputs_read.rs",
        "heiko_luau_plugins",
        "Luau root outputs read adapter routes via heiko-luau-plugins",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/outputs_read.rs",
        "heiko_outputs",
        "Luau root outputs read adapter binds heiko-outputs",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/phones_management.rs",
        "heiko_phones",
        "Luau root phones management adapter binds heiko-phones",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/plan_screen.rs",
        "heiko_luau_plugins",
        "Luau root plan screen routes via heiko-luau-plugins",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/plan_screen.rs",
        "heiko_plan",
        "Luau root plan screen binds heiko-plan",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/plugin_chats.rs",
        "heiko_luau_plugins",
        "Luau root plugin chats adapter binds heiko-luau-plugins",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/plugin_details.rs",
        "heiko_luau_plugins",
        "Luau root plugin details adapter binds heiko-luau-plugins",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/plugin_directory.rs",
        "heiko_luau_plugins",
        "Luau root plugin directory adapter binds heiko-luau-plugins",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/settings.rs",
        "heiko_luau_plugins",
        "Luau root settings adapter binds heiko-luau-plugins",
    ),
    (
        "heiko-ui-rune/src/shell/luau_root/sidebar.rs",
        "heiko_phones",
        "Luau root sidebar opens the heiko-phones plugin surface",
    ),
    (
        "heiko-ui-rune/src/shell/mcp_summary.rs",
        "heiko_mcp",
        "MCP summary projects configured servers from heiko-mcp",
    ),
    (
        "heiko-ui-rune/src/shell/search.rs",
        "heiko_phones",
        "shell search routes to the heiko-phones plugin surface",
    ),
    (
        "heiko-ui-state/src/route.rs",
        "heiko_issues",
        "route classification recognizes heiko-issues pages",
    ),
    (
        "heiko-ui-state/src/route.rs",
        "heiko_luau_plugins",
        "route classification recognizes heiko-luau-plugins pages",
    ),
];

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/")
        .to_owned()
}

/// Every plugin, by the name its crate has in Rust: `heiko_vcs`.
fn plugins() -> BTreeSet<String> {
    // The Rust plugins, and the Luau ones heiko comes with (ADR 0051).
    let luau = crates().join("../plugins");
    [crates().join("plugins"), luau]
        .iter()
        .flat_map(|dir| std::fs::read_dir(dir).expect("a plugins folder"))
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry.path().join("Cargo.toml").exists()
                || entry.path().join("heiko.toml").exists()
        })
        .map(|entry| entry.file_name().to_string_lossy().replace('-', "_"))
        .collect()
}

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("a source directory") {
        let path = entry.expect("an entry").path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if path.is_dir() {
            if name == "tests" || name == "client_tests" {
                continue;
            }
            sources(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            if name.ends_with("_tests.rs") || name == "client_tests.rs" {
                continue;
            }
            found.push(path);
        }
    }
}

/// `text` without its test modules (`#[cfg(test)]` before a `mod`, to
/// the brace that closes it) and its comment lines.
fn code(text: &str) -> String {
    let mut code = String::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if line.trim_start().starts_with("#[cfg(test)]") {
            // To the module, then to its closing brace.
            let mut opened = false;
            for line in lines.by_ref() {
                if !opened {
                    opened = line.trim_start().starts_with("mod ")
                        && line.trim_end().ends_with('{');
                    if line.trim_start().starts_with("mod ")
                        && line.trim_end().ends_with(';')
                    {
                        break;
                    }
                    continue;
                }
                if line == "}" {
                    break;
                }
            }
            continue;
        }
        if line.trim_start().starts_with("//") {
            continue;
        }
        code.push_str(line);
        code.push('\n');
    }
    code
}

/// Whether `code` names `plugin` as a Rust path (`plugin::`) or as a
/// quoted string literal (`"heiko-foo"` or `"heiko_foo"`).
fn names(code: &str, plugin: &str) -> bool {
    let needle = format!("{plugin}::");
    let path_hit = code.match_indices(&needle).any(|(at, _)| {
        code[..at]
            .chars()
            .last()
            .is_none_or(|before| !(before.is_alphanumeric() || before == '_'))
    });
    if path_hit {
        return true;
    }
    let dashed = plugin.replace('_', "-");
    let quoted_dashed = format!("\"{dashed}\"");
    let quoted_underscored = format!("\"{plugin}\"");
    code.contains(&quoted_dashed) || code.contains(&quoted_underscored)
}

#[test]
fn the_kernel_names_no_plugin_but_what_is_listed() {
    let plugins = plugins();
    let mut found: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for krate in [
        "heiko-ui",
        "heiko-ui-data",
        "heiko-ui-kit-rune",
        "heiko-ui-plugin",
        "heiko-ui-rune",
        "heiko-ui-state",
        "heiko-ui-tree-rune",
        "heiko-remote",
    ] {
        let mut files = Vec::new();
        sources(&crates().join(krate).join("src"), &mut files);
        for file in files {
            let text = std::fs::read_to_string(&file).expect("a source");
            let code = code(&text);
            let relative = file
                .strip_prefix(crates())
                .expect("under crates/")
                .to_string_lossy()
                .into_owned();
            for plugin in &plugins {
                if names(&code, plugin) {
                    found
                        .entry(relative.clone())
                        .or_default()
                        .insert(plugin.clone());
                }
            }
        }
    }
    let allowed = |file: &str, plugin: &str| {
        ALLOWED.iter().any(|(at, name, _)| {
            *at == file && (*name == "*" || *name == plugin)
        })
    };
    let named: Vec<String> = found
        .iter()
        .flat_map(|(file, plugins)| {
            plugins
                .iter()
                .filter(|plugin| !allowed(file, plugin))
                .map(move |plugin| format!("{file} names {plugin}"))
        })
        .collect();
    assert!(
        named.is_empty(),
        "the kernel names plugins:\n{}",
        named.join("\n")
    );
    let stale: Vec<String> = ALLOWED
        .iter()
        .filter(|(file, plugin, _)| {
            *plugin != "*"
                && !found
                    .get(*file)
                    .is_some_and(|names| names.contains(*plugin))
        })
        .map(|(file, plugin, _)| format!("{file} no longer names {plugin}"))
        .collect();
    assert!(
        stale.is_empty(),
        "take these off the list:\n{}",
        stale.join("\n")
    );
}

fn collect_markdown_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("a docs directory") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            collect_markdown_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "md") {
            out.push(path);
        }
    }
}

/// The workspace's `gix` names a hash. gix-hash refuses to build with
/// none, and only jj-lib turns one on otherwise, so a crate that uses gix
/// without jj-lib in the build (`cargo build -p heiko-demo`) broke.
#[test]
fn workspace_gix_names_a_hash_so_every_crate_builds_alone() {
    let root = crates().parent().expect("repo root").join("Cargo.toml");
    let manifest: toml::Table =
        toml::from_str(&std::fs::read_to_string(root).unwrap()).unwrap();
    let features = manifest["workspace"]["dependencies"]["gix"]
        .get("features")
        .and_then(toml::Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        features
            .iter()
            .any(|f| matches!(f.as_str(), Some("sha1" | "sha256"))),
        "workspace gix features: {features:?}"
    );
}

/// Every relative Markdown link in `README.md` and `docs/**/*.md` resolves
/// on disk from the linking file's directory (issue #8).
#[test]
fn docs_relative_markdown_links_resolve() {
    let repo_root = crates().parent().expect("repo root").to_owned();
    let mut md_files = vec![repo_root.join("README.md")];
    collect_markdown_files(&repo_root.join("docs"), &mut md_files);
    md_files.sort();

    let mut broken = Vec::new();
    for file in md_files {
        let text = std::fs::read_to_string(&file).expect("markdown file");
        let parent = file.parent().expect("file parent");
        for (line_idx, line) in text.lines().enumerate() {
            let mut rest = line;
            while let Some(open) = rest.find("](") {
                rest = &rest[open + 2..];
                let Some(close) = rest.find(')') else {
                    break;
                };
                let raw = rest[..close].trim();
                rest = &rest[close + 1..];
                // Strip optional title and fragment.
                let dest = raw.split_whitespace().next().unwrap_or("");
                let dest = dest.split('#').next().unwrap_or("");
                if dest.is_empty()
                    || dest.starts_with("http://")
                    || dest.starts_with("https://")
                    || dest.starts_with("mailto:")
                    || dest.starts_with("file://")
                {
                    continue;
                }
                if !parent.join(dest).exists() {
                    let rel = file
                        .strip_prefix(&repo_root)
                        .unwrap_or(&file)
                        .display();
                    broken.push(format!("{rel}:{} -> {dest}", line_idx + 1));
                }
            }
        }
    }
    assert!(
        broken.is_empty(),
        "broken relative Markdown links:\n{}",
        broken.join("\n")
    );
}
