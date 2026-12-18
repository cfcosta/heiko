# 0089: Plugins own their client surfaces

- Status: accepted. Follows [0045](0045-everything-is-a-plugin.md),
  [0055](0055-gpui-is-the-interface-s-alone.md),
  [0064](0064-a-tool-gives-its-step-and-the-host-draws-it.md),
  [0067](0067-full-elm-unification-and-symmetric-capabilities.md),
  [0068](0068-first-class-luau-agent-and-ui-hooks.md), and
  [0069](0069-rust-core-boundaries-and-god-file-modularization.md).
- Date: 2026-12-18

## Context

When the default Luau client (`client/default/src/`) took over visual layouts
and legacy Rust `Node` layout trees were retired from the plugin crates, the
Rust data projections and action handlers for plugin cards and outputs stayed in
the Rune shell (`crates/heiko-ui-rune/src/shell/luau_root/`):

- `ui_state/cards/` (~5,000 lines across `tool_output.rs`, `tool_artifacts.rs`,
  `vcs_cards.rs`, `vcs_landed.rs`, `codemode_card.rs`, `outputs_read.rs`,
  `outputs_destination.rs`)
- `ui_dispatch/cards.rs` (~800 lines handling 21 plugin-specific action kinds)
- `state.rs` calling `outputs_destination::finish_save` directly on
  `HostUpdate::PluginActionFinished`

This breaks ADR 0045 and ADR 0069 in three ways:

1. **The shell hardcodes plugin identities**: `heiko-ui-rune` names
   `"heiko-tools"`, `"heiko-vcs"`, `"heiko-codemode"`, and `"heiko-outputs"` and
   re-parses their wire payloads via `heiko-ui-plugin::wire_dto`.
2. **Double capture per frame**: `luau_root.rs` captures four card modules twice
   each frame—once to serialize `window.state.<key>` and a second time to build
   native Rune `El` slots.
3. **Growing god-layer**: Every new plugin card or screen adds another file to
   `ui_state/`, `ui_dispatch/`, and `luau_root.rs` instead of living in the
   plugin that owns the domain.

## Decision

### 1. Generic `ClientSurface` contract in `heiko-ui-plugin`

`heiko-ui-plugin` defines a toolkit-free, `heiko-ui-state`-free surface
extension contract that any `UiPlugin` can register on its `Manifest`:

- **`ClientSurface` trait** (registered via `Manifest::client_surface(...)` and
  exposed through `Registry`):
  - `key(&self) -> &'static str`: the top-level `window.state.<key>` name.
  - `dedicated_plugin_route(&self) -> bool`: whether this surface owns its
    plugin route (suppressing the fallback settings slot).
  - `capture(&self, cx: &ClientSurfaceCx<'_>) -> Option<ClientSurfaceOutput>`:
    produces `{ view: serde_json::Value, slots: Vec<NativeSlot> }` in a single
    pass.
  - `dispatch(&self, kind: &str, payload: &Value, cx: &mut ClientActionCx<'_>) -> bool`:
    handles client dispatch actions belonging to this surface.
  - `on_plugin_action_finished(&self, event: &PluginActionFinished, cx: &mut ClientActionCx<'_>)`:
    optional hook invoked when a host plugin action completes.
- **`NativeSlot` descriptors** (toolkit-free data in `heiko-ui-plugin`):
  - `Mark`: status/tool mark icon
  - `Receipt`: formatted tool receipt row
  - `Diff`: unified diff content (`old`/`new` or unified text, language,
    expanded state)
  - `Image`: decoded or base64 image payload with mime/alt metadata
- **`ClientSurfaceCx` & `ClientActionCx`**:
  - Read-only context for projection (current route, active run tool cards and
    landed changes, repo metadata, expanded card set, `local_ui`, merged
    `plugin_ui`, fetched trees, project plugin metadata, synced run summaries,
    connection/pairing status).
  - Mutable action sink for dispatch (`toggle_card`, `local_ui_get`/`set`/`remove`,
    `set_plugin_ui`, `emit_plugin_act`, `emit_plugin_act_with_request`,
    `plugin_fetch`, `navigate_run`).

### 2. The Rune shell keeps only a generic mount

`heiko-ui-rune`:

- Calls `registry.capture_client_surfaces(&cx)` once per frame, inserts every
  returned `(key, view)` into `window.state`, and renders all returned
  `NativeSlot` specs into a single generic `NativeSlotMounts` table.
- Forwards `Effect::Dispatch` to `registry.dispatch_client_surface(...)`.
- Forwards `HostUpdate::PluginActionFinished` to
  `registry.notify_plugin_action_finished(...)`.
- Deletes `luau_root/ui_state/cards/` and `luau_root/ui_dispatch/cards.rs`.

### 3. Plugin crates own their cards and outputs

- `heiko-codemode` owns `codemode_card`.
- `heiko-tools` owns `tool_output` and `tool_artifacts`.
- `heiko-vcs` owns `vcs_cards` and `vcs_landed`.
- `heiko-luau-plugins` owns `outputs_read` and `outputs_destination` (the
  host-side pagination and save-confirmation surfaces for the built-in
  `heiko-outputs` Luau plugin).

## Consequences

- `heiko-ui-rune` has zero hardcoded references to plugin cards or outputs and
  captures each surface once per frame instead of twice.
- Plugin crates stay toolkit-free (ADR 0055) and depend only on
  `heiko-ui-plugin` and `heiko-ui-data` (ADR 0069), never on `heiko-ui-state`
  or `heiko-ui-rune`.
- The remaining per-screen splits in `luau_root/ui_state/`, `ui_dispatch/`, and
  `native_slots/` can migrate onto the same `ClientSurface` contract
  incrementally.
