# Luau UI Tests

Headless Rune UI tests written in Luau and executed through `heiko-plugin test`
(and automatically in CI via `heiko-built-in-tests`).

## Running

```sh
# Run all app-wide UI tests (no Rust recompile when editing .luau files)
cargo run --release -p heiko-plugin -- test tests/ui

# Filter or watch while iterating
heiko-plugin test tests/ui --filter onboarding --verbose
heiko-plugin test tests/ui --watch
```

## Where tests belong

- `screen_<feature>.luau` owns its selectors, viewport cases, and regressions.
  Put shell navigation and search in `screen_navigation.luau` and
  `screen_search.luau`. Keep new-run pickers and submit in
  `screen_composer.luau`, and transcript and run actions in `screen_chat.luau`.
- `journeys.luau` runs scenarios that start from a fresh workspace and cross
  screen boundaries. Desktop and phone use the same scripted host.
- `layout_sweep.luau` holds cross-screen rendering and generated layout checks.
  `screen_harness.luau` tests the screen assertions themselves.

Name tests for an action and an observable result. Open the smallest fixture
that fits the test, or start fresh for an onboarding journey. Scope setup
helpers to the suite that owns them.

## Writing a test

Register tests with `t.screen(name, function(app) ... end)` (available both
here and inside any plugin's `tests/*.luau` files):

```lua
local heiko = require("heiko")
local t = heiko.test

t.screen("example", function(app)
	app:phone()
	app:open("ready")
	app:assert_visible("Skip to app")
	app:assert_layout_clean()
	app:click("Skip to app")
	t.equal(app:route(), "Inbox { done: false, item: None }")
end)
```

`app:phone()` is a 390 × 844 window; `app:preview()` is the phone as
`--demo --phone` draws it, in the middle of a 1440 × 900 window, with the
layout laws held inside the phone. `layout_sweep.luau` opens every demo
screen on desktop, phone, and phone preview. Feature suites own focused
phone checks that require more than the shared width law.

`heiko-plugin types` includes the full `ScreenApp` and `ProbedElement` Luau
type definitions.

- `assert_present(selector)` checks for a laid-out element even when scrolled offscreen.
- `assert_visible(selector)` requires nonzero painted bounds inside the viewport and clip.
- `assert_hittable(selector)` checks that Rune routes a click at the element's center to it or to an interactive descendant.
- `assert_inside(selector, container)` checks that the whole element fits inside the named container.
- `assert_layout_clean()` checks horizontal overflow. It does not test vertical containment or whether a control can be clicked.

After clicking, assert the exact outgoing event and the visible outcome.
Opening a fixture establishes state. It does not exercise the clicks that lead there.

For journeys that span persistence or a real host reply, use the Rune runner
with `Host::drive` and the shared fixture in `crates/heiko-ui/tests/common/screen.rs`.
The chat and MCP suites cover Fork, image attachments, and saving server
configuration. The megamerge suite also checks the Workspace sibling fork,
its checkout, and landing it onto its parent.

```sh
cargo nextest run --release -p heiko-ui -E 'test(chat::) | test(mcp::) | test(megamerge::golden_3)'
```

## Property-based UI tests (`t.screen_property`)

Use `t.screen_property(name, function(draw, app) ... end, opts)` to drive
Hegel generators against a reused headless Rune session (`app:reset()` runs
before each case, and `--seed` / `--cases` / `--reproduce` all work):

```lua
local g = t.gen

t.screen_property("random widths stay within viewport", function(draw, app)
	app:resize(draw(g.integers({ min = 360, max = 1920 })), 900)
	app:open(draw(g.sampled_from(app.screens())))
	app:assert_layout_clean()
end, { cases = 25 })
```

Plugins can also mount their own `heiko.ui` trees directly via
`app:render_tree(node)` and assert emitted click actions via
`app:take_tree_actions()` (see `plugins/heiko-ask/tests/ui.luau`,
`plugins/heiko-todo/tests/ui.luau`, `plugins/heiko-issues/tests/ui.luau`,
and `plugins/heiko-constitution/tests/ui.luau`).
