# heiko-agent

[`Agent`](src/agent.rs) combines a model, instructions, tools, plugins
and limits. The [runner](src/runner.rs) drives one conversation using
an [`Llm`](../heiko-ai/src/llm.rs) and a [`Store`](../heiko-store/src/lib.rs).
The host supplies both. [Named agents](../plugins/heiko-agents/) manage
their own Inboxes, workspaces and handoffs outside the loop.

## Start and resume a session

This test uses the crate’s development dependencies to run offline with
a scripted model and an in-memory SQLite store.

```rust
use heiko_agent::agent::Agent;
use heiko_testing::{block_on, scripted::ScriptedModel};

#[test]
fn continue_a_session() {
    block_on(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let model = ScriptedModel::new()
            .turn(|t| t.text("Which file?"))
            .turn(|t| t.text("README.md"));
        let agent = Agent::new(model);
        let first = agent.run("Choose a file.", &store).await.unwrap();
        let next = agent.resume(&first.run)
            .run("Use the README.", &store).await.unwrap();

        assert_eq!(next.run, first.run);
        assert_eq!(next.text, "README.md");
    });
}
```

`resume` continues a finished run in the same store. Its transcript,
turn numbers and usage carry forward. [Limits](src/limits.rs) apply
to each start. See the [session tests](tests/sessions.rs) for typed
results, model changes and continuation.

For streaming, call `Agent::start`, take a handle with `Run::control`
to steer or cancel, then read [events](src/event.rs) with `Run::events`.
`Run::outcome` waits for completion and drops unread events.

## Tools and plugins

- Wrap a [`TypedTool`](src/tool.rs) with `typed` to derive its argument
  schema. The [tool test](tests/tool.rs) shows registration-ready code
  and checks how invalid inputs fail.
- A running tool can call another through `ToolCtx::call`. [Nested calls](tests/nested.rs)
  share the run and return their results to the calling tool.
- A [`Plugin`](src/plugin.rs) adds tools and prepares a `PluginRun` for
  each start. [Compaction](../../plugins/heiko-compaction/) is one
  example of a plugin that rewrites context.

See the [agent loop](../../docs/reference/agent-loop.md) for event order,
tool scheduling, cancellation and retries. Enable the `serde` feature to
serialize run events and tool outputs.

## Testing

```sh
cargo nextest run --release -p heiko-agent
```

[Integration tests](tests/main.rs) share one binary. The [compile-fail
tests](tests/compile.rs) use `trybuild`. After a toolchain change, review
any regenerated diagnostics in [tests/ui](tests/ui/).
