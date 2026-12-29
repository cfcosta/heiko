//! heiko's own plugins repository (ADR 0027): where it lives, and what it
//! starts with.

/// The plugins repository's directory under heiko's data directory.
pub const ROOT: &str = "luau-plugins";

/// What the repository starts with: what it is for, and the instructions
/// runs in it read.
pub fn first_files() -> Vec<(String, String)> {
    vec![
        ("README.md".into(), README.into()),
        ("AGENTS.md".into(), AGENTS.into()),
    ]
}

const README: &str = "# heiko's plugins\n\n\
    Plugins written in Luau, one folder each: `heiko.toml`, `src/plugin.luau` \
    with modules beside it, tests under `tests/`, and a README. Run `heiko-plugin test <folder>` \
    to check a draft. Publish it to `main` to make it available after the \
    registry runs its checks.\n";

const AGENTS: &str = "# Writing heiko's plugins\n\n\
    This repository holds heiko's Luau plugins. Load the `heiko-plugins` skill \
    before you write or change one: it has the interface, the view pieces \
    and how to test. Run a plugin's tests with `heiko-plugin test <folder>` before you \
    commit. A plugin is active once its commit is on `main`.\n";
