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
	t.equal(app:route(), "Home")
end)
```

`heiko-plugin types` includes the full `ScreenApp` and `ProbedElement` Luau
type definitions.
