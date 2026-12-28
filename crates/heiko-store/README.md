# heiko-store

The [Backend trait](src/lib.rs) defines how the host and agent loop
reserve sessions, accept input, write turns, finish and resume. A
`Store` is a shared `Arc<dyn Backend>`. The crate has no database driver.

Use `transcript` for the current conversation, `timeline` for the
ordered history of messages, context edits and plugin entries, and
`records` for a single plugin's records. The store also tracks usage,
publication and the owner and optional checkout of each session.

See [session storage](../../docs/reference/storage.md) for the lifecycle
and [heiko-store-sqlite](../heiko-store-sqlite) for the implementation
and state machine tests.
