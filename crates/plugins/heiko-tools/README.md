# heiko-tools

Heiko builds the coding tools on the host and draws their cards on
desktop and phone. The host runs commands through a pseudo-terminal
for personal sessions with a checkout. The UI receives streamed output
and the state of each process.

## What it provides

| Item                          | What it is                                                                     |
| ----------------------------- | ------------------------------------------------------------------------------ |
| `ToolsUi`                     | The plugin’s implementation of the coding tool cards                           |
| `ui::NAME`                    | `"heiko-tools"`, the name both halves go by                                    |
| `ui::State`                   | The fold of the run's artifact grants, the same live and reloaded              |
| `ui::Action`, `ActionReply`   | What a card asks the host half (a range of a granted artifact), and the answer |
| `ui::ReadView`                | A `read` card's view of a call: path, range and lines                          |
| `ui::artifact_status`         | Whether a finished call left an artifact, with its metadata, or why not        |
| `ui::diff_of`                 | The diff an `edit` or `write` call made                                        |
| `ui::output_lines`            | A call's output lines: its result, or the output so far                        |
| `ui::listing`, `listing_card` | `DirListing`, the parsed `ls` details, and its card                            |
| `details`                     | `Listing`, `Entry`, `EntryKind`: what `ls` puts in its result's details        |
| `artifact_grant`              | `ArtifactGrant`, `Artifact`, `ArtifactRecord` and `fold_grants`                |

Command cards show cleaned output and process status. `edit` and
`write` cards show the diff they made. `ls` cards show the directory.

## How it fits

The default `host` feature includes [ToolsHost](src/half.rs), which
selects tools for a session. Disable default features to build only the
UI and shared card types. Register the UI with the plugin registry.

```rust
use heiko_ui_plugin::Registry;

let plugins = Registry::new().with(heiko_tools::ToolsUi);
```

The host registers `heiko_tools::ToolsHost` for this plugin.

## Testing

```sh
cargo nextest run --release -p heiko-tools
```

`tests/ui.rs` checks what the cards read from a call: diffs, `read`
line numbers, output so far, and the artifact grant fold. Several are
Hegel property tests.

## Further reading

- [Coding tools reference](../../../docs/reference/tools.md)
- [Plugins: a plugin's UI](../../../docs/reference/plugins.md)
- [Code Mode artifact ranges](../../../docs/reference/codemode-artifact-ranges.md)
- [0004: Coding tools live in an optional crate](../../../docs/decisions/0004-coding-tools-optional.md)
- [0017: Plugins bring their own UI](../../../docs/decisions/0017-plugins-bring-their-ui.md)
- [0030: Host halves are crates](../../../docs/decisions/0030-host-halves-are-crates.md)
