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

A plugin registers a [`ClientSurface`](../../crates/heiko-ui-plugin/src/client_surface.rs)
on its manifest. Its `capture` method reads a `ClientSurfaceHost` and
returns a view and the native slots for that view together. Rune places
the view at `window.state.<key>` and mounts those slots in the same frame.
The Luau client chooses the layout.

The surface parses its own actions. It reads the current route and data
again through `ClientActionHost` before emitting an operation. A bound
text input also goes through `permits_edit` before Rune hands over the
draft. Old callbacks lose access when the corresponding field disappears,
changes owner or starts waiting for a reply.

For example, [agent management](../../crates/plugins/heiko-agents/src/ui/management/mod.rs)
owns `window.state.agents`. Its `page` selects the overview, a conversation
panel, Inbox notices or the full timer page. Both the projection and the
actions use the [same page selection](../../crates/heiko-ui-plugin/src/agents/management.rs).
Rune keeps the secret editor native. The agent plugin can request the
editor for the selected agent without receiving the secret text.

## Replies and drafts

A [submission](../../crates/heiko-ui-plugin/src/client_surface/submission.rs)
associates a plugin and operation ID with the submitted draft. Only a
matching success can release unchanged fields. A rejection keeps the
input for correction.

On a full phone resync, queued operations keep waiting. If a delivered
operation has no result, the form explains that the outcome is unknown.
A late result can still resolve that attempt until the person submits a
replacement. Reconnecting never repeats a delivered operation on its own.

## Consequences

The shell handles native rendering, navigation and transport. The plugin
owns the data shown on its pages and the actions those pages can issue.
See [client extension points](../reference/client-extension-points.md)
for the supported slots and dispatch flow.
