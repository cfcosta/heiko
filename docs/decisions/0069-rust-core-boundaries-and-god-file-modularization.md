# 0069: Rust core boundaries and god-file modularization

- Status: accepted. Amends [0030](0030-host-halves-are-crates.md) and [0045](0045-everything-is-a-plugin.md).
- Date: 2026-11-29

## Context

The Rust core is meant to be a small, decoupled kernel of primitives and
interfaces, while plugins wire into it through `heiko-ui-plugin` traits, slots,
and services, and the `heiko` binary crate serves as the single composition
root.

An audit of crate boundaries and module structure surfaced three structural
debt clusters:

1. **`heiko-ui` linked 10 plugin crates directly.**
   `crates/heiko-ui/Cargo.toml` declared direct production dependencies on
   `heiko-tools-host`, `heiko-vcs-host`, `heiko-direnv`, `heiko-mcp-host`,
   `heiko-phones`, `heiko-decide`, `heiko-sqlite`, `heiko-chatgpt`,
   `heiko-tools`, and `heiko-plugins`, solely to host `halves()`,
   `app_services()`, and default `install()` inside
   `crates/heiko-ui/src/hosted.rs`. Every other file in `heiko-ui/src/` was
   already plugin-agnostic.
2. **Three production `-host` → `-host` dependencies between plugins.**
   - `heiko-luau-plugins-host` and `heiko-agents-host` both depended directly
     on `heiko-vcs-host` for `Identity`, `Project`, `trunk`, `files_under`,
     `description_of`, and `commit_folder_on_trunk` — even though
     `heiko_ui_plugin::vcs::{Vcs, Repository}` already abstracts VCS access.
   - `heiko-agents-host` depended directly on `heiko-luau-plugins-host` for
     `MANIFEST`, `Manifest`, `Root`, `long_string`, `Files`, `evaluate`, and
     `run_tests`.
3. **Cross-plugin settings ownership gap on `HostCx`.**
   While `HostCx::publish` already enforces `services.scope_plugin()` ownership
   so a plugin cannot spoof records under another plugin's namespace,
   `HostCx::save_settings` and `HostCx::save_settings_in` still accepted an
   arbitrary `plugin: &str` without verifying it matched the scoped plugin.
4. **Four monolithic god-files.**
   - `crates/plugins/heiko-luau-plugins/src/ui.rs` (4,353 lines)
   - `crates/plugins/heiko-luau-plugins-host/src/agent.rs` (2,972 lines)
   - `crates/heiko-ui-remote/src/view.rs` (2,846 lines)
   - `crates/heiko-ui-remote/src/workspace.rs` (2,654 lines)

_(Previously audited items — `WORKSPACE_PLUGIN` using slot name `"heiko.vcs"`,
dollar-free UI event logs, and `HostCx::publish` record ownership — were
already resolved prior to this ADR.)_

## Decision

1. **Move plugin composition completely out of `heiko-ui` into `heiko`.**
   - Move `halves()`, `app_services()`, and default registry installation from
     `crates/heiko-ui/src/hosted.rs` into `crates/heiko/src/lib.rs`.
   - Remove all 10 direct plugin crate dependencies from
     `crates/heiko-ui/Cargo.toml` `[dependencies]`. `heiko-ui` becomes a pure,
     plugin-agnostic host library driven solely by `heiko-ui-plugin`.
2. **Enforce `HostCx` ownership on settings writes.**
   - Reject `HostCx::save_settings` and `HostCx::save_settings_in` whenever
     `self.services.scope_plugin()` is `Some(owner)` and `owner != plugin`,
     closing the remaining cross-plugin state-mutation path.
3. **Eliminate all production `-host` → `-host` crate dependencies.**
   - Extend `heiko_ui_plugin::vcs::Repository` with `trunk`, `files_under`,
     `description_of`, and `commit_folder_on_trunk`, implemented by
     `JjRepository` in `heiko-vcs-host`, and expose `Arc<dyn Vcs>` via host
     service `services::names::VCS`. Remove `heiko-vcs-host` from production
     `[dependencies]` of `heiko-luau-plugins-host` and `heiko-agents-host`.
   - Move pure package primitives (`MANIFEST`, `Manifest`, `Root`,
     `long_string`) into `crates/heiko-luau/src/package.rs`, define a
     `heiko_ui_plugin::luau::{LuauPackages, CompiledPackage}` service trait
     (`services::names::LUAU_PACKAGES`) provided by `LuauPluginsHost`, and
     remove `heiko-luau-plugins-host` from production `[dependencies]` of
     `heiko-agents-host`.
4. **Split the four god-files into focused submodules.**
   - `heiko-luau-plugins/src/ui/` (`mod`, `state`, `embed`, `actions`,
     `commands`, `chrome`, `pages`, `run`, `tests`)
   - `heiko-luau-plugins-host/src/agent/` (`mod`, `mailbox`, `hooks`, `tools`,
     `reach`)
   - `heiko-ui-remote/src/view/` (`mod`, `types`, `folding`, `history`,
     `events`, `tests`)
   - `heiko-ui-remote/src/workspace/` (extract `keys`, `events`, `navigation`,
     `cards`, `fork`, `submit` alongside existing submodules)

## Consequences

- `heiko-ui` has zero production dependencies on any plugin crate, and no
  `crates/plugins/*-host` crate depends on any other `*-host` crate in
  production.
- Scoped plugins can neither spoof records nor overwrite another plugin's
  persisted settings via `HostCx`.
- All four core UI/runtime hubs are split into cohesive, maintainable
  submodules with unchanged public APIs.
