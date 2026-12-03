# heiko-constitution

Checks a heiko run's tool calls and final answer against the project's
rules, asking the decider how likely each rule is broken. A call past a rule's
block mark is refused with the rule, so the model can fix it; one
between its marks runs, flagged for a person; a final answer that
breaks a rule goes back, up to `max_holds` times. It is a Luau plugin
heiko comes with (ADR 0050): this folder is its package, with the tests and the fixtures the demo
shows of it.

## What it provides

| Item               | What it is                                                                  |
| ------------------ | --------------------------------------------------------------------------- |
| `NAME`             | `"heiko-constitution"`, the plugin's name and its folder's                  |
| `FILES`            | Its Luau files by their paths in its folder, which heiko-luau-plugins loads |
| `DEMO_RUN`         | The state and view after each check of the demo's run                       |
| `DEMO_PAGES`       | The demo's rules page in each state its screens show                        |
| `DEMO_DECLARATION` | What the plugin declares, as the demo lists it among heiko's Luau plugins   |

The Luau, under `src/`:

| File              | What it is                                                                        |
| ----------------- | --------------------------------------------------------------------------------- |
| `plugin.luau`     | The plugin: `start`, `before_tool`, `before_stop`, its view, its page and actions |
| `lib/rules.luau`  | Rules: targets, checking a rule, reading one back, editing, what a rule reads     |
| `lib/checks.luau` | What the decider is asked, the records a check makes, their fold, the counts      |
| `lib/page.luau`   | The project's page: the editor's draft, Try it, and the page's tree               |
| `src/inbox.luau`  | The project's inbox items: a final answer a rule holds, by run                    |
| `tests/*.luau`    | Its tests: cases, properties and a state machine, against fake runs               |

A rule applies to tool arguments (`edit.newText` is every `newText` in
an `edit` call's arguments, however deep) or to the final answer
(`final answer`). The rules, the review queue and what the checks did
live in the plugin's store in each project, and the page edits them.

A final answer a rule holds for the person is an item in the project's
inbox (ADR 0075), one a run: Send it back (`send_back`) tells the run
the rules its answer breaks, and Let it through (`fine`) takes it off
the queue. A flagged call stays on the page's Review tab. The sidebar's
row carries no count and no mark.

## How it fits

heiko-luau-plugins-host lists it among the Luau plugins heiko comes with
(`BUILT_IN`), always active. It needs a TypeSafe key: without one,
nothing is checked. `heiko-demo` draws it from the fixtures, as the demo
runs no Luau; `heiko-plugin test` checks each fixture is what the plugin
leaves and draws.

## Testing

```sh
target/release/heiko-plugin test plugins/heiko-constitution   # its Luau tests, no compiling
target/release/heiko-plugin test plugins/heiko-constitution --bless   # writes its fixtures anew
cargo nextest run --release -p heiko-built-in-tests -E 'test(/^constitution::/)' --run-ignored only
```

`heiko-plugin test` loads the plugin as heiko does and runs its Luau tests.
`tests/fixtures.luau` makes the demo's fixtures, which it holds to
`fixtures/`; a case there checks the demo run's stats and marks, and the
store's review item and answers. `tests/inbox.luau` holds the inbox
item's lifecycle as a state machine, and draws its detail on the desktop
and a phone.
`heiko-built-in-tests/tests/constitution/live.rs` asks the real decider and is
ignored without `TYPESAFE_API_KEY` (`--run-ignored only`). heiko-ui's
`tests/constitution.rs` runs it in a host.

## Further reading

- [docs/reference/constitution.md](../../docs/reference/constitution.md)
- [docs/reference/plugins.md](../../docs/reference/plugins.md), section
  "`heiko-constitution`: rules checked on specific calls"
- [ADR 0050: heiko's own plugins, in Luau](../../docs/decisions/0050-heiko-s-plugins-in-luau.md)
