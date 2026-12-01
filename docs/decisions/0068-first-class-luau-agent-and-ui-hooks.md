# 0068: First-class Luau agent and UI hooks

- Status: accepted. Amends [0050](0050-heiko-s-plugins-in-luau.md), [0055](0055-gpui-is-the-interface-s-alone.md), and [0060](0060-tool-calls-stand-on-a-spine.md).
- Date: 2026-11-29

## Context

User-authored and forked Luau plugins sit behind a single `PluginRun`
(`LuauRun`) and a single `UiPlugin` (`heiko-luau-plugins`). Four remaining
expressiveness gaps kept Luau plugins from full parity with built-in Rust
plugins:

1. **No cascading `rewrite_context` on `Trigger::Overflow`.**
   `Runner::rewrite_context` already cascades across Rust `PluginRun`s on
   `Trigger::Overflow` when an earlier rewrite still leaves estimated tokens at
   or above the model's context window. Because all Luau plugins share one
   `LuauRun`, `LuauRun::rewrite_context` stopped at the first Luau plugin that
   returned a rewrite (for example, `heiko-fast-compaction`), preventing
   subsequent Luau compactors (`heiko-tree-compaction`, `heiko-compaction`)
   from running to resolve the overflow.
2. **Narrow agent hook payloads and decisions.**
   - `before_tool` could only allow or block a call; it could not rewrite tool
     arguments (even though `Runner::prepare` already re-validates mutated
     arguments against `ArgumentSchema`), nor did it see `parent` / `nested` or
     argument rewrites made by earlier Luau plugins.
   - `after_tool_result` received only truncated text and an integer count of
     images; it did not see `output.details`, `output.structured`, per-image
     metadata (`mime_type`, decoded `bytes`), or `parent`, and could not update
     `output.details`.
   - `on_event` dropped nested tool calls (`parent: Some(_)`), sub-agent
     lifecycle (`RunStart`, `RunEnd`), `TurnEnd` with full `Usage`, and
     `PluginCharged` with `Usage`, while `turn_end` and `run_end` exposed only
     scalar `cost` and summed `tokens` instead of the full `Usage` breakdown.
3. **Hardcoded Luau keybinding whitelist (`KEYS = &["ctrl-2"]`).**
   `heiko-luau-plugins` could only register `"ctrl-2"` at startup because
   `heiko-ui-plugin::Manifest::key` required `&'static str` and
   `heiko-ui-remote::workspace::bind_keys` ran once at initialization.
   Arbitrary user plugins declaring `keys = { ["alt-g"] = "board" }` could
   never receive their shortcuts without editing Rust core.
4. **No plugin-declared accent color.**
   `Roles::plugin` mapped every plugin name via a hash into a fixed palette;
   neither Luau plugins nor Rust plugins could declare a semantic accent token
   from the theme palette.

## Decision

Lift all four gaps cleanly without breaking existing invariants:

- **Cascading `rewrite_context` on `Trigger::Overflow`.**
  When `view.trigger == Trigger::Overflow`, `LuauRun::rewrite_context` updates
  a working transcript and re-estimates tokens (`tokens_after` via
  `estimate_message_tokens`) after each valid Luau rewrite, continuing to
  subsequent active Luau plugins in order while `view.window` is known and
  `tokens >= window`. Subsequent plugins receive the updated transcript,
  updated `tokens`, updated `rewrite::summary`, and `in_conversation` slices
  against the updated transcript. `drops_conversation` is OR-combined across
  applied rewrites, and a valid partial rewrite is preserved if a later plugin
  returns `nil` or errors. Non-overflow triggers keep first-winner semantics.
- **Richer agent hooks:**
  - `before_tool`: add `heiko.rewrite_args(args)` returning
    `{ decision = "rewrite", args = args }`. `LuauRun::before_tool` validates
    that `args` is a JSON object (failing closed otherwise), mutates
    `call.args` so later Luau plugins see the updated arguments, and exposes
    `parent` and `nested = true` on nested calls. `Runner::prepare`
    re-validates modified arguments against the tool's `ArgumentSchema` before
    the tool executes, rejecting malformed rewrites cleanly.
  - `after_tool_result`: pass `details` and `structured` (when present and
    within the hook payload byte cap), replace the bare `images` integer with
    an array of `{ mime_type, bytes }` entries (omitted when there are no
    images), pass `parent` alongside `nested = true`, and allow
    `heiko.result(text, { flag = ..., details = ... })` to update
    `output.details`.
  - `on_event`, `turn_end`, and `run_end`: extend `EVENTS` with `"run_start"`,
    `"run_end"`, `"turn_end"`, and `"plugin_charged"`; lift the `parent: None`
    filter on `tool_start`/`tool_end` (passing `parent` when nested); include
    `delay_ms` on `retry` and `trigger` on `context_rewritten`; and pass the
    full `usage` breakdown (`input`, `output`, `cache_read`, `cache_write`,
    `reasoning`, `total_tokens`, per-bucket `cost`) on `turn_end`,
    `plugin_charged`, `Hook::TurnEnd`, and `Hook::RunEnd`.
- **Dynamic manifest-declared keybindings:**
  - Add `Manifest::listed_keys(list, press)` to `heiko-ui-plugin` (mirroring
    `Manifest::listed_commands`) and remove `heiko_luau_plugins::KEYS`.
  - Resolve all static (`Manifest::key`) and dynamic (`Manifest::listed_keys`)
    plugin shortcuts through a single deterministic `resolve_plugin_keys`
    pipeline in `heiko-ui-remote`, rebuilt on `Workspace::new` and
    `Workspace::set_catalog` and dispatched from the workspace's keydown
    handler.
  - Reject unparseable strokes, bare typing keys without a non-shift shortcut
    modifier (except function keys `f1`–`f20`), and any collision with core
    workspace, `TextInput`, or `Terminal` reserved shortcuts. First valid
    declarer in registry / active-plugin order wins deterministically; if a
    plugin is disabled or removed, its key is immediately released to the next
    claimant.
- **Plugin-declared semantic accent tokens:**
  - Define `Accent` (`orange`, `teal`, `yellow`, `cyan`, `blue`, `sky`,
    `purple`, `green`) in `heiko-ui-data` and map each variant to the theme's
    palette in `heiko-ui-kit::theme::Roles::accent` / `Roles::plugin_with`.
  - Allow Luau plugins to declare `accent` in `heiko.toml` and/or
    `heiko.plugin { accent = "..." }` (validated at parse/load time) and Rust
    plugins to declare `Declaration::accent(Accent)`, propagating through
    `CatalogEntry` / `PluginInfo` into `heiko-ui-remote::plugins::accent`.
  - Plugins that omit `accent` continue to fall back to the deterministic
    FNV-1a name hash in `Roles::plugin`.

## Consequences

- Multi-stage Luau compaction chains (such as `heiko-fast-compaction` followed
  by `heiko-tree-compaction` and `heiko-compaction`) now cascade automatically
  on context overflow.
- User Luau plugins can safely sanitize/rewrite tool inputs, inspect and
  enrich structured tool results and image metadata, observe sub-agent runs and
  per-turn token/cost usage, bind arbitrary non-reserved keyboard shortcuts
  live without restarting heiko, and choose a theme-safe semantic accent color.
