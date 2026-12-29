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

## Choosing a root

Run a journey against the embedded Luau root or the native recovery
interface. The default is the embedded client. Use the same seed and
case count when comparing behavior. `app:root()` verifies the requested
renderer is on screen and returns its identity. For a packaged screen,
a fallback to native recovery fails this check even if the controls
still respond.

```sh
for root in packaged native; do
  heiko-plugin test tests/ui --screen-root "$root" --screen-platform phone \
    --filter 'onboarding workflow' --seed 42 --cases 8 --json
done
```

Use `app:phone()` with desktop fixtures to exercise a plugin screen at
phone width. The `--screen-platform phone` harness runs with an empty
plugin registry. For a paired client with the shipped plugin interfaces,
use the [phone tests](../../crates/heiko-phone/src/rune_phone.rs).
The GitHub revocation test covers a synced grant without a local checkout.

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

A helper that two files need lives in `helpers/`, and a test file requires it
by its file name. Look there before writing a local one:

- `require("ui")`: finding elements, clicks, text and button checks, and
  filters over the events the app sent.
- `require("fixtures")`: `Catalog` and `Run` host payloads with their
  defaults filled in, and the seeding several suites share.
- `require("transcript")`: checks on transcript rows.

## Writing a test

Register tests with `t.screen(name, function(app) ... end)` (available both
here and inside any plugin's `tests/*.luau` files):

```lua
local heiko = require("heiko")
local t = heiko.test

t.screen("example", function(app)
	app:phone()
	app:open("ready")
	app:assert_visible("Back to repositories")
	app:assert_layout_clean()
	app:click("Back to repositories")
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

- `take_desktop_actions()` drains the same queue as `take_open_urls()`
  and preserves each `action` and `target`. Check `take_clipboard()` separately.
  Neither queue performs the requested operation on the real desktop.
- `resolve_file_dialog(path)` answers a pending native chooser with a
  simulated path. Pass `nil` to cancel. A second answer fails until another
  chooser opens.
- `active_project()` reads the active project ID for navigation checks.
- `assert_present(selector)` checks for a laid-out element even when scrolled offscreen.
- `assert_visible(selector)` requires nonzero painted bounds inside the viewport and clip.
- `assert_hittable(selector)` checks that Rune routes a click at the element's center to it or to an interactive descendant.
- `assert_inside(selector, container)` checks that the whole element fits inside the named container.
- `assert_layout_clean()` checks horizontal overflow. It does not test vertical containment or whether a control can be clicked.

After clicking, assert the exact outgoing event and the visible outcome.
Opening a fixture establishes state. It does not exercise the clicks that lead there.

For journeys that span persistence or a real host reply, use the Rune runner
with `Host::drive` and the shared fixture in `crates/heiko/tests/common/screen.rs`.
The chat and MCP suites cover Fork, image attachments, and saving server
configuration.

```sh
cargo nextest run --release -p heiko -E 'test(chat::) | test(mcp::)'
```

## Property-based UI tests (`t.screen_property`)

Use `t.screen_property(name, function(draw, app) ... end, opts)` to drive
Hegel generators against an isolated headless Rune session (`app:reset()` runs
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
`plugins/heiko-issues/tests/ui.luau`,
and `plugins/heiko-constitution/tests/ui.luau`).

## Stateful Rune workflows

Use `t.screen_machine(name, spec, opts)` for sequences where the next legal
action depends on earlier user input and host messages. It runs the same
Hegel scheduler as `t.machine`. Each case, shrink and replay resets the Rune
session and calls `spec.init(draw, app)`. Return a model containing the app
and independent expected state. Rules get `(model, draw)`. Call `t.assume`
before touching the UI to reject an inapplicable rule. The invariant runs
at initialization and after every accepted step. The driver captures
commands, so a rule can delay a reply while other actions run.

[launch_workflow.luau](launch_workflow.luau) uses the same steps for two checks.

- A breadth-first traversal replays the shortest path to each of six
  modeled states, then tests every outgoing transition on desktop and
  phone. The counts guard against accidentally losing a path. Several
  states share a route, so the model also checks launch IDs and status.
- Hegel explores longer histories, including repeated taps, resize, an
  unrelated run with the same prompt, retries and late replies. Every
  submission needs a new ID. A retry must reuse the complete payload.

Run the regular checks or stress just the generated machine from a checkout
inside the dev shell. Use a matching binary because the test library is
compiled into the runner.

```sh
cargo build --release -p heiko-plugin
export HEIKO_PLUGINS_DIR="$PWD/plugins"
target/release/heiko-plugin test tests/ui --filter 'launch workflow'
target/release/heiko-plugin test tests/ui --filter 'preserves intent' --seed 42 --cases 50
```

For a failure, keep the filter and replace the seed and case options with
`--reproduce '<blob>'` from Hegel's output. The deterministic tests report
an action path. Neither test mode enumerates unmodeled controls, arbitrary
host states or all possible histories. For disk persistence, use the real
host tests described above.

### Replaying issue regressions

Keep Luau test files directly under `tests/ui`. The runner only discovers
files at the top level when given an explicit suite directory (#160).

The files named `regression_*.luau` hold the headless replays for
#135 through #157 and #159. The [MCP editor tests](mcp_save.luau) cover
#158. These tests run with the regular suite. Use
`target/release/heiko-plugin test tests/ui --filter '#143'` to isolate a
numbered regression. Earlier issue reports may refer to the previous
`audits/ui` location. Run the probes with the simulated host, including
repository removal and failed writes.

### Nightly exploration

Nightly runs tests with `workflow` in the file or test name, using 100
generated cases per machine. Its seed is the GitHub run ID. To repeat a
night locally use the same revision, the runner built above and the logged
seed in `target/release/heiko-plugin test tests/ui --filter workflow --cases 100 --timeout 600 --seed <run-id>`.

[Personal drafts](personal_workflow.luau) tracks the draft while the user
visits agents on desktop and phone. Only an explicit submit can start work.
The request carries the text and has no agent identity.

[fixture_workflow.luau](fixture_workflow.luau) assigns each registered demo
fixture to a route family. Both viewports exercise search, cancellation and
submission or the corresponding onboarding action. Add new fixtures to the
family table. [fault_workflow.luau](fault_workflow.luau) injects unrelated
and matching shipping failures and repeated repository fetch failures.

[Run entry](run_entry_workflow.luau) checks that personal requests stay
personal after visiting agent sessions through five entry paths.
[Import](onboarding_workflow.luau) varies clone completion order, early
exits and late replies. [Model retries](model_workflow.luau)
check the original model and effort after a default change.
[Plugin workflows](plugin_workflow.luau) exercise agent configuration,
failed creation, retry and delayed scheduling.
[Conversations](client_conversations.luau) checks owner isolation,
duplicate titles and scroll restoration on desktop and phone.
