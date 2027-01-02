# heiko-ai

Use one client per account and one session per run. Clones share the
client's pool and retry allowance. A session owns the settings and input
cache for one conversation. The agent uses the same `Llm` and `LlmSession`
traits as a standalone caller.

| Client                   | Route                                                                                                  | What carries across turns                                                                            |
| ------------------------ | ------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------- |
| `client::OpenAi`         | ChatGPT plan, Responses over WebSocket                                                                 | The server can retain a previous response on the connection. Eligible turns send only the new input. |
| `google::Google`         | Google AI plan, Interactions over HTTPS with SSE                                                       | Reuse the HTTP pool and locally converted steps. Send the full conversation.                         |
| `openrouter::OpenRouter` | OpenRouter Responses over HTTPS with SSE                                                               | Reuse the HTTP pool and locally converted Responses items. Send the full input.                      |
| `keyed::Keyed`           | Any provider with an API key, or a server: chat completions, Messages or Responses over HTTPS with SSE | Reuse the HTTP pool. Send the full conversation.                                                     |

`providers::providers()` lists the providers that come with heiko and the
models each one sells. See
[Model providers](../../docs/reference/model-providers.md).

For OpenAI, `OpenAi::chatgpt` uses WebSockets. The separate
[`OpenAi::chatgpt_with_http_fallback` constructor](../../docs/decisions/0090-chatgpt-http-fallback.md)
allows a full POST on the same account and model after an explicit,
unsupported upgrade. A successful fallback selects HTTP for 30 seconds
before one caller probes WebSockets again. Use `HttpFallback::StandardOnly`
to preserve Lite interruption. `AllowLocalCancellation` explicitly accepts
losing that feature over HTTP. The fallback constructor rejects sessions
that require an output token ceiling the plan cannot enforce.

## Run a turn

The following function runs inside Tokio and uses a saved
[ChatGPT sign-in](../../docs/reference/chatgpt-sign-in.md). Keep the client
and session across turns. The [`AttemptBudget` example](src/retry/attempt.rs)
also shows the provider-neutral interface.

```rust,no_run
use std::time::Duration;
use heiko_ai::{
    chatgpt::{ChatGpt, Store},
    client::OpenAi,
    event::Accumulator,
    history::Transcript,
    llm::Settings,
    message::{Message, StopReason, UserContent, UserMessage},
    retry::AttemptBudget,
};
use tokio::time::Instant;

async fn ask(model: String) -> Result<(), Box<dyn std::error::Error>> {
    let auth = ChatGpt::new(Store::open_default()?);
    let account = auth.active()?.ok_or("sign in with ChatGPT first")?;
    let client = OpenAi::chatgpt(auth, account);
    let mut session = client.session(Settings { model, ..Default::default() }).await?;
    let mut history = Transcript::default();
    history.push(Message::User(UserMessage {
        content: UserContent::Text("Why is the sky blue?".into()),
        timestamp: 0,
    }));
    let budget = AttemptBudget::default()
        .with_deadline(Instant::now() + Duration::from_secs(90));
    let mut stream = session.respond_history(&history, 0, &budget);
    let mut answer = Accumulator::new();
    while let Some(event) = stream.next().await {
        answer.push(event)?;
    }
    drop(stream);
    budget.wait_for_idle().await;
    let message = answer.finish()?;
    eprintln!("attempts = {}", budget.number());
    if message.stop_reason != StopReason::Stop {
        return Err(format!("unexpected terminal {:?}", message.stop_reason).into());
    }
    println!("{}", message.text());
    history.push(Message::Assistant(message));
    Ok(())
}
```

For a live UI, use `answer.push_with_delta(event)?` to get each accepted
text, thinking or tool argument fragment back without cloning the event.
A tool fragment borrows its call ID from the open block. Use the final
message for authoritative content and parsed arguments.

A response has one start, ordered content and one terminal. For tools,
wait for `StopReason::ToolUse` and check `arguments_error` on each call.
A provider can still report failure after `ToolCallEnd`. An unfinished
SSE record, dropped connection or conflicting generation ID ends the turn
with an error. When a Responses provider supplies a final `output` array,
its calls must agree with the streamed items on positions, names, IDs,
completion and argument values. Equivalent JSON spelling is allowed.
A provider can omit the array and rely on the completed items.

`respond` accepts a message slice. `respond_with` also takes a budget.
`respond_history` uses the revision of an owned `history::Transcript` to
skip rescanning its prefix. Append new messages with `push` or `extend`.
Truncating, replacing or cloning the history invalidates prefix identity.
The lane still checks the complete continuation conditions. A changed
setting or a late tool result can force a full request.

## Retries, cancellation and accounting

- Give each logical input a fresh `AttemptBudget`. Configure it before
  cloning. Its default three attempts include the initial request, protocol
  recovery, a fallback and any delayed retry, in total. The agent and
  plugin requests use [`call::InferenceCall`](../../docs/reference/inference.md#one-logical-call).
  Standalone callers can use that same decision loop. A `Retry` effect
  already reserves the next attempt. When managing retries directly with
  `budget.retry`, wait for its returned duration. Use `observed()` to
  require separate admission for each send.
- A transient pre-dispatch failure or explicit refusal can qualify.
  A lost reply after possible delivery, an acknowledgement, usage or
  output prevents automatic repetition. A transient error class alone
  cannot authorize a resend. Hints longer than the local cap end retries.
  The shared client allows 16 extra reservations in a burst and replenishes
  four per second. Initial requests are free. Set `retry_rate` to `None`
  to disable the shared limit.
- Drop the stream to cancel. Call `wait_for_idle().await` **after** dropping
  it for local cleanup, including a bounded HTTP tail or Lite interrupt.
  Pooled connections may remain open and a remote service may still charge
  for work. An absolute deadline includes caller pauses. Once polled, a
  timed SSE stream releases its HTTP slot on expiry even if the caller
  keeps the stream. The reader can still collect already decoded fragments
  and the terminal. The SSE progress timer runs only while waiting for
  more input.
- `budget.history()` records delivery, route, HTTP status and version,
  request ID, wait time, first output, wire bytes and recovery when
  available. A reserved attempt can be unsent. Use per-attempt evidence
  for attribution across concurrent sessions. Treat provider IDs and
  diagnostics as sensitive. Request and response debug output omits
  credentials and bodies.
- `heiko_messages::Usage` also travels on failures. Built-in adapters
  keep the last nonempty usage snapshot per attempt. A later report
  replaces it. Repeated progress reports count once. Plan costs use
  model-table estimates when available. A reported OpenRouter dollar
  charge can contribute to the total without a component breakdown.
  Abandoning a response can leave usage unknown.

## Tune limits

| Boundary           | Defaults                                                                                           | Configuration                                  |
| ------------------ | -------------------------------------------------------------------------------------------------- | ---------------------------------------------- |
| HTTP               | 128 active calls, 256 waiters, 16 dials, 8 idle sockets per origin for 60 s                        | `http::Limits`                                 |
| SSE                | 120 s to first event and between progress events, 16 MiB per inference event, 64 MiB per turn      | `sse::SseLimits` for the timers and turn bytes |
| WebSocket I/O      | 16 dials, 30 s to connect, 15 s to upgrade, 30 s to write, 1 s to close, 16 MiB incoming message   | `ws::io::connection::SocketLimits`             |
| WebSocket queues   | 256 lanes, 256 waiters, 1,024 content events or 16 MiB per reader, 128 MiB shared, 64 MiB per turn | `ws::io::driver::QueueLimits`                  |
| WebSocket affinity | 5 s wait, 5 min stall and idle timeouts, 55 min rotation                                           | `ws::proto::pool::Limits`                      |

Both transports default to a 30 s admission timeout and a 64 MiB
encoded request limit. Set `max_waiting = 0` to reject overflow immediately.
A slow WebSocket reader can lose its own turn with an explicit error.
Queue payload limits exclude allocator overhead, transcript history,
application-held values and socket buffers.

Use `OpenAi::with_limits` with a connector, or call `with_limits` on
`Google` or `OpenRouter` before cloning. HTTPS defaults to pooled HTTP/1.1.
Set `prefer_http2` to offer HTTP/2 by ALPN. Set `max_idle_per_host = 0`
for one-shot HTTP/1.1. Keep separate clients for different accounts,
origins with different trust requirements and different dialers.

## Adapter migration

Existing `LlmSession` implementations can keep accepting slices. The default
`respond_with` delegates to `respond` and supplies no transport tracking.
Adapters using the SSE driver can attach the budget with
`SseTurn::with_budget` and share a cloneable `http::Client` with
`drive_sse_with_client`. Use `Request::post_json_limited` with
`client.max_request_bytes()` to stop encoding oversized JSON early.

Low-level WebSocket users need to update these interfaces.

- `Connector::connect` returns the byte stream and its authenticated
  `http::Request<()>` together. Remove the separate `request` method.
- Pass a bounded Tokio sender to `ws::io::connection::spawn`.
  `ConnectionHandle::send` returns `false` when full or closed.
- Match `ConnectionEvent::Frames` and consume each frame and length in
  order. `Closed` includes a retry hint and typed socket error.
  `Stopped` distinguishes closed, overloaded, timed-out and unsupported
  sessions.
- `Body::input` uses `responses::input::InputItems`. `Body::new` still
  accepts a vector. Prefer `iter()` for reading and `Body::with_items`
  when sharing pages. `as_slice()` materializes a contiguous view lazily.

## Verify locally

From the workspace root, run the inference checks and optional extended
properties without contacting a provider.

```sh
scripts/check-inference.sh
cargo nextest run --locked --release -p heiko-ai -p heiko-agent --run-ignored only
```

See the [benchmark guide](../../docs/reference/testing.md#benchmarks),
[WebSocket protocol](../../docs/reference/openai-websocket.md) and
[agent retry policy](../../docs/reference/agent-loop.md).
The `chatgpt_probe` and `cache_probe` examples make live requests.
