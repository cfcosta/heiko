# heiko-codemode

Codemode runs a Luau script that can call the session's tools. The
`host` feature enables execution. Desktop and phone both use
`CodemodeUi` to render live calls and their stored results.

The host starts each script with the session's store, persists successful
writes and tracks artifact grants. It also accounts for recursive
inference across retries and restarts. These private records stay out of
the card state. Cards use the public call data, nested tool events and
result details. Only the counts of committed saves and deletions appear
in the store receipt.

- [Codemode tools and script environment](../../../docs/reference/codemode.md)
- [Inference and context](../../../docs/reference/codemode-inference.md)
- [Restoring the inference budget](../../../docs/reference/codemode-inference-traces.md)

The tests in `tests/store.rs` compare every prefix of a generated write
history with an independent map. The tests in `tests/ui.rs` check card
rendering and replay. The inference tests use scripted providers.
