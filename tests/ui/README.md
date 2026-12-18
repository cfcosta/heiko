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

## Root matrix comparison

To run the same registered journeys under both the native root and the packaged
Luau root with explicit case accounting, identical seeds and case counts, owner
verification on every window, and portable semantic trace comparison:

```sh
# Pack the default Luau client root bundle once
export HEIKO_PLUGINS_DIR="$PWD/plugins"
heiko-plugin pack-client client/default --out /tmp/heiko-default-root.bundle
export HEIKO_CLIENT_BUNDLE=/tmp/heiko-default-root.bundle

# Run the suite matrix across both roots with JSON accounting
heiko-plugin test tests/ui \
  --screen-root-matrix native,packaged \
  --seed 42 \
  --json

# Replay a filtered state machine with a known seed and case count
heiko-plugin test tests/ui \
  --screen-root-matrix native,packaged \
  --filter 'onboarding workflow' \
  --seed 42 \
  --cases 8 \
  --json

# Exclude intentional layout-only checks (layout_sweep) while keeping workflows
heiko-plugin test tests/ui \
  --screen-root-matrix native,packaged \
  --exclude-layout-only \
  --seed 42

# Supply explicit semantic selector mappings when a root renames controls
heiko-plugin test tests/ui \
  --screen-root-matrix native,packaged \
  --selector-map path/to/selectors.json \
  --seed 42
```

Matrix mode enumerates test identities once, reports `expected_tests`,
`selected_tests`, `excluded_tests`, `excluded_by_reason`, and per-root
`executed_tests`, `passed_tests`, `failed_tests`, and `executed_cases`.
Intentional layout-only checks (`layout_sweep`) are separated from portable
behaviors and workflows; a layout-only exclusion can never silently exclude a
workflow or state machine. Single-root invocations (`--screen-root native`,
`--screen-root packaged`, or `--screen-root <file.bundle>`) continue to work
unchanged.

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

- `take_desktop_actions()` drains the same queue as `take_open_urls()`
  and preserves each `action` and `target`. Check `take_clipboard()` separately.
  Neither queue performs the requested operation on the real desktop.
- `resolve_file_dialog(path)` answers a pending native chooser with a
  simulated path. Pass `nil` to cancel. A second answer fails until another
  chooser opens.
- `workspace_selection()` reads the project, repository and run filters,
  and selected file as `{ project, repo, run, file }`. Unset values are
  `json.null`. A selected file is a pair of repository ID and relative path.
  Also check the rendered file list when testing filters.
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
`plugins/heiko-todo/tests/ui.luau`, `plugins/heiko-issues/tests/ui.luau`,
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

[project_workflow.luau](project_workflow.luau) keeps one expected draft per
project, independently of the rendered text. It checks the desktop sidebar
and phone search paths, verifies each submitted project and prompt, then
returns to the first project to check the sent draft was cleared.

[fixture_workflow.luau](fixture_workflow.luau) assigns each registered demo
fixture to a route family. Both viewports exercise search, cancellation and
submission or the corresponding onboarding action. Add new fixtures to the
family table. [fault_workflow.luau](fault_workflow.luau) injects unrelated
and matching shipping failures and repeated repository fetch failures.

[Run entry](run_entry_workflow.luau) checks project inheritance across
five entry paths and a failed request arriving during typing elsewhere.
[Onboarding](onboarding_workflow.luau) varies clone completion order,
retry, Skip and keyboard submission. [Model retries](model_workflow.luau)
check the original model and effort after a default change.
[Plugin workflows](plugin_workflow.luau) exercise agent configuration,
failed creation, retry and delayed scheduling. [Workspace](workspace_workflow.luau)
covers selection, pending actions, host rejection and refreshed files.
The [fork machine](regression_fork_workflow.luau) repeats submission
while a fork is pending.

### Measuring transitions

From the repository root, run the same sweep as Nightly.

```sh
export HEIKO_PLUGINS_DIR="$PWD/plugins"
nix develop -c cargo run --profile release-tests -p heiko-plugin \
  --example ui_transitions > ui-transitions.json
jq '.counts' ui-transitions.json
jq -r '.starts[] | . as $s | .edges | to_entries[] |
  select(.value.contract == null) | [$s.screen, $s.mode, .key] | @tsv' ui-transitions.json
```

Each start is a registered fixture at 1440×900 or 390×844. The denominator
is distinct control IDs per start for buttons, tabs, links, segments,
checkboxes, switches and radios exposed by the driver. Duplicate IDs,
offscreen centers and intercepted clicks are listed under `excluded`.
Each eligible control gets one isolated click after reset. The driver
checks horizontal layout, records element changes and workspace event
kinds, and compares supported selectors against an expected route,
overlay, local selection or command. Some command checks also validate
the destination and arguments, including issue identity, plan version
and which scheduled item is being cancelled. Other checks cover only
the command kind. Failures include the viewport, fixture and selector.
Use workflow tests for full payloads and response ordering.

Divide `route + overlay + command + selection` by `clicked` for the fraction of clicks
with a passing outcome check. `unmodeled` clicks still get a layout check.
`navigated` counts changes to the full route, including parameters.
`navigation_pairs` groups these by source and destination route family.
Repeated sidebar controls count once per start, so the ratio is sensitive
to shell changes. This bounds the scan to one click from a fixture.
Scrolling, typing, keyboard shortcuts, later states and host responses
require separate histories. A changed element alone cannot prove success.
