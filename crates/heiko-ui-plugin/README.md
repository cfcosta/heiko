# heiko-ui-plugin

A Rust plugin registers its interface with `UiPlugin`. Its manifest says
where views appear and how to fold records into the run. A plugin that
also runs on the computer supplies a matching `HostHalf`. A UI-only
registration can contribute client surfaces without any host state.

## What it provides

| Item                                    | What it is                                                                                                            |
| --------------------------------------- | --------------------------------------------------------------------------------------------------------------------- |
| `UiPlugin`                              | The UI half: its `State`, `Data` and `Settings` types, and its `manifest`                                             |
| `HostHalf`                              | Runs `agent_plugins` per session and handles `catalog`, `data`, `act`, `launcher` and `resume`                        |
| `Fold`                                  | A plugin's state in a run, folded from its records with `apply`, live and from history                                |
| `PluginHost`                            | What a plugin keeps on the host; any `Default` type is one                                                            |
| `Manifest`, `Page`, `Point`             | Where the UI goes: pages, points a plugin declares, and contributions to points                                       |
| `SlashCommand`                          | A composer command a plugin adds                                                                                      |
| `points`                                | The points `heiko-ui` declares (`STATUS`, `CARD`, `TRANSCRIPT`, `SIDEBAR`, `ACTIVITY`, `SETUP`, …) and their contexts |
| `Registry`                              | `with` registers a UI and `with_host` binds a matching host implementation                                            |
| `RunCtx`, `RepoCtx`, `ScopedHostCx`     | What a host half gets: the run, its repository, and the host's context                                                |
| `RepoId`                                | A repository's own id, kept when its folder moves: what plugins key its data on                                       |
| `RunCx`                                 | What a fold reaches in a run: transcript anchors and tool cards                                                       |
| `ViewCx`, `Handle`                      | What a view gets as it draws, and a window's way back to its plugin                                                   |
| `PluginValue`                           | A plugin's value with its type erased: typed in use, JSON on the wire                                                 |
| `Services`                              | Values the host hands plugins by type                                                                                 |
| `Model`, `PluginModel`, `AskSettings`   | The person's model outside any run (`HostCx::model`), its use booked to the plugin                                    |
| `Jobs`, `JobCx`, `JobInfo`, `LiveRepos` | Jobs the host keeps for plugins (`HostCx::jobs`), with progress and a page the status bar shows                       |
| `PluginInfo`, `Group`, `Seam`, `Note`   | A plugin's entry on the Plugins screen                                                                                |
| `placed`, `PLACE`, `REWRITE`            | Keys that say where history shows a published record                                                                  |

## How it fits

[`heiko-plugins`](../heiko-plugins/src/lib.rs) registers interfaces.
[`heiko`](../heiko/src/lib.rs) adds host implementations once at startup.
For example, the browser has an interface and a host implementation.
The output reader and destination picker need only an interface.

```rust
let registry = heiko_ui_plugin::Registry::new()
    .with(heiko_outputs::OutputsUi)
    .with_host(heiko_browser::BrowserUi, heiko_browser::BrowserHost);
```

`with_host` can also replace an interface registration of the same
name. The registry orders contributions by the plugin declarations.
At startup, each configured host creates the state of its declared
`HostHalf::Host` type. [Its instance](src/registry/hosted.rs) owns that
state together with the matching plugin. Cloning a handle shares the
same instance. Starting a second host creates independent state.

A UI-only registration has no initialization step. If a registered host
implementation fails to start, Heiko reports its name and omits its
instance. Other plugins can still start.

## Features

| Feature   | What it adds                                                                                |
| --------- | ------------------------------------------------------------------------------------------- |
| `testing` | `heiko_ui_plugin::testing`: `FakeRun`, `run_ctx`, `fold` and `with_view`, to test a UI half |

Plugin crates turn it on in their dev-dependencies.

## Testing

```sh
cargo nextest run --release -p heiko-ui-plugin
```

The tests are unit tests in `src/` (`registry.rs`, `value.rs`, `host.rs`,
`services.rs`, `jobs.rs`). `heiko-ui`'s `tests/plugin_services.rs` drives the
model and jobs on a host.

## Further reading

- [docs/reference/plugins.md](../../docs/reference/plugins.md), "A plugin's
  UI"
- [docs/decisions/0017-plugins-bring-their-ui.md](../../docs/decisions/0017-plugins-bring-their-ui.md)
- [docs/decisions/0029-every-plugins-settings-in-a-pane.md](../../docs/decisions/0029-every-plugins-settings-in-a-pane.md)
- [docs/decisions/0030-host-halves-are-crates.md](../../docs/decisions/0030-host-halves-are-crates.md)
- [docs/decisions/0006-plugin-crates.md](../../docs/decisions/0006-plugin-crates.md)
- [docs/decisions/0044-memory-imports-what-other-agents-learned.md](../../docs/decisions/0044-memory-imports-what-other-agents-learned.md):
  the model and jobs services, and keys
- [docs/reference/testing.md](../../docs/reference/testing.md): the `testing`
  feature among the test tools
