# Luau UI Tests

Headless GPUI UI tests written in Luau and executed through `heiko-plugin test`
(and automatically in CI via `heiko-built-in-tests`).

## Running

```sh
# Run all app-wide UI tests (no Rust recompile when editing .luau files)
cargo run --release -p heiko-plugin -- test tests/ui

# Filter or watch while iterating
heiko-plugin test tests/ui --filter onboarding --verbose
heiko-plugin test tests/ui --watch
```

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
screen at all three under the laws, and `phone.luau` checks what the laws
alone let slip on a phone.

`heiko-plugin types` includes the full `ScreenApp` and `ProbedElement` Luau
type definitions.

## Property-based UI tests (`t.screen_property`)

Use `t.screen_property(name, function(draw, app) ... end, opts)` to drive
Hegel generators against a reused headless GPUI session (`app:reset()` runs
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
