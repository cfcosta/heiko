# 0066: Built-in Luau plugins can be forked and disabled

- Status: accepted. Amends [0051](0051-luau-plugins-are-packages.md).
- Date: 2026-11-29

## Context

heiko ships built-in Luau packages (`heiko-memory`, `heiko-compaction`,
`heiko-titles`, `heiko-github`, `heiko-reasoning`, `heiko-notify`, and others)
so the agent has a full suite of capabilities out of the box while keeping the
Rust core small. Previously, `heiko-luau-plugins-host` forbade any package in
the person's plugins repository (`heiko-plugins`) from taking a built-in's name
and kept every built-in permanently active. Customizing or disabling a built-in
required editing heiko's own install tree.

## Decision

- **Plugins-repo overrides.** A package on the `heiko-plugins` repository's
  trunk may take a built-in Luau plugin's name and override it, keeping the
  built-in's slot order (so overriding `heiko-fast-compaction` keeps its place
  ahead of `heiko-compaction`). Arbitrary project repositories never load
  plugins from their workspaces, so they cannot shadow built-ins.
- **Explicit approval or one-click fork.** Overriding a built-in never happens
  silently:
  - A one-click **Fork built-in** action (`Act::ForkBuiltIn`) copies the
    shipped package into `heiko-plugins` on trunk via `commit_folder_on_trunk`
    and seeds `allowed.json` with the shipped declaration so edits that do not
    grow capabilities activate once their tests pass.
  - A manually added package naming a built-in without an existing approval in
    `allowed.json` asks the person to allow `"overriding the built-in <name>"`
    (alongside any capabilities it declares) before activating, and cannot
    shadow the built-in in `in_workspace` or pass `ready` until approved.
  - A one-click **Revert to built-in** action (`Act::RevertBuiltIn`) removes
    the override folder from trunk, clears its approval entry, and restores
    the shipped package.
- **Fail-closed override semantics.** When a built-in has an override on trunk
  that fails to load (`Broken`), fails its tests (`Failing`), or waits for
  approval (`Waiting`), the shipped built-in is **not** silently substituted:
  the plugin stays inactive until the person fixes, allows, or reverts it.
  Likewise, if a forked built-in breaks inside a `heiko-plugins` run workspace,
  `in_workspace` drops it rather than substituting the shipped built-in.
- **Per-plugin disable.** Any plugin — shipped built-in, forked built-in, or
  user plugin — can be toggled off and back on (`Act::SetEnabled`), persisted
  atomically in `disabled.json` beside `allowed.json`. A disabled plugin has
  `Standing::Disabled` and never runs in `active` or `in_workspace`.

## Consequences

- Every shipped Luau plugin is inspectable, forkable, and customizable from the
  Plugins screen without touching heiko's installation or recompiling Rust.
- A broken fork cannot quietly execute different (shipped) policy behind the
  person's back; it surfaces an explicit failure state with a one-click revert.
- `Entry` gains `overrides_built_in: bool` (`#[serde(default)]`) and `Standing`
  gains `Disabled`, keeping wire compatibility with older JSON payloads.
