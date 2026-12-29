# heiko-ui

This library runs agents for the [Heiko app](../heiko/src/main.rs).
[Host](src/host.rs) runs sessions on Tokio and sends events to the
[workspace](../heiko-ui-state/src/workspace.rs). The [Rune frontend](../heiko-ui-rune)
renders the desktop interface. The [mirror](src/mirror.rs) lets paired
phones use the same host. [`heiko serve`](src/serve.rs) runs it headlessly.

## Sessions and repositories

A [session](../../docs/reference/storage.md) belongs to the personal
workspace or a named agent. It keeps its owner and optional checkout
when reopened. Each session with a checkout works in its own jj workspace.

A named agent's [private workspace](../../docs/decisions/0091-agent-workspaces.md)
holds its programs, apps, skills and memory. When the agent starts a code
change from its Inbox, the host opens a separate [issue-linked session](src/host/issues.rs)
in an authorized repository. See [repository access and shipping](../../docs/reference/vcs.md)
for the permissions and review flow.

[HostConfig](src/host/config.rs) defines the storage and configuration paths.
The app installs the plugins, and [hosted](src/hosted.rs) initializes their
host services.

## Running and testing

From the repository root, run the app, try the scripted demo, or run this
crate's tests.

```sh
cargo run --release -p heiko
cargo run --release -p heiko -- --demo
cargo nextest run --release -p heiko-ui
```

This crate tests [workspace behavior](tests/headless_workspace.rs) and
[paired device sync](tests/sync_seam_model.rs). The app's integration
tests cover [Inbox changes](../heiko-host-app/tests/host/team/changes.rs) and
[pull requests](../heiko-host-app/tests/push.rs) with local repositories and a fake
forge.
