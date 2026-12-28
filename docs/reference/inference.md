# Inference transport

These rules apply to `heiko-ai` and the runner that consumes its events.
Keep the transport tests offline. Use the real decoders, the accumulator
and the runner to check the same contract from bytes to tool dispatch.

## One logical call

For one input, `call::InferenceCall` owns the answer, the attempt budget and
the charges outside the answer. It never opens a socket or sleeps. Both
the agent and plugin requests drive it with the same loop. A standalone
caller can use the same transitions.

| Input or effect                      | Driver action                                                                                           |
| ------------------------------------ | ------------------------------------------------------------------------------------------------------- |
| `Input::Ready`                       | Begin the input or wake at the requested retry time.                                                    |
| `Effect::Send`                       | Admit one request, pass `call.budget()` to the session and own just that stream.                        |
| `Effect::Read` or `Effect::Emit`     | Forward any accepted fragment once. Feed the next event or `Input::Closed` at EOF.                      |
| `Effect::Retry`                      | Report the previous attempt, drop the stream and release its permit. Wait until the absolute `at` time. |
| `Input::Cancel` or `Input::Deadline` | Interrupt the call, including a wait for another attempt.                                               |
| `Effect::Finish`                     | Drop the stream and consume the result with `into_parts()`.                                             |
| `Effect::Ignore`                     | Keep the current state. An early wakeup cannot start another send.                                      |

During backoff the next attempt is already reserved. Only the current
stream can supply events. Discard events from an old stream before
dispatching its successor. For deterministic tests, use `advance_at` with
the recorded time and jitter sample. The driver supplies deadline and
cancellation signals even when a provider is silent.

The agent checks cancellation and the absolute deadline before polling
the stream. If output stays ready, it yields and checks for steering
after at most 128 events. A steering cut retains completed calls and
partial text. Cancellation, a missing terminal and a grammar error stop
tool execution. A zero delay still yields once. A context repair starts a
different input under the original run deadline.

Add the usage returned by `into_parts()` to the answer's own usage once.
The separate total includes earlier attempts and a charge on a rejected
terminal. An attempt observer sees that individual charge too. Plugin
requests with an observer use `AttemptBudget::observed()` to require
admission before every send. Internal recovery and fallback are disabled
on those requests.

## Event boundaries

A Google Interactions or Responses SSE event ends at a blank line.
Accept LF, CRLF and CR, split anywhere in a byte stream. Strip one leading
UTF-8 BOM. EOF and read failure never supply missing delimiters. A complete
terminal event ends the turn even if the server later resets the body.
Ignore comments and unknown, well-formed event types. Fail the turn on
invalid UTF-8, malformed JSON, a malformed known payload or a frame over the
limit. The default inference line and accumulated data limit is 16 MiB.
The general-purpose SSE decoder still offers an explicit lenient EOF flush
for callers that need it. A turn that already consumed bytes cannot
dispatch a new HTTP request, even if the only input was a heartbeat.
The first terminal closes the turn, including within a single parser batch.

## Tool safety

A truncated turn cannot authorize tools. A Responses incomplete event must
carry the matching status and a known reason. Accept the historical missing
status on a completed text response only. Preserve usage even on an error.
An executable Google function call needs an ID, a name, a closed step
and an argument object. An explicit `{}` represents no inputs. Streamed
argument fragments must be strings whose concatenation encodes an object.
Missing arguments or an empty fragment without a complete object must
never become a valid empty call.

## Attempt diagnostics

Create an `AttemptBudget` with the desired `RetryPolicy` for each new
inference input. Pass it to `LlmSession::respond_with` on the initial
call and on retries. The caller can inspect `history()` on either outcome.
The records preserve the ordering of protocol recoveries and delayed
attempts, their delivery state, status, code, request ID and any HTTP wait
hint. They omit headers containing credentials and the request and response
bodies. An account's latest refusal is a convenience for displaying account
state. Use the turn's budget for retry decisions.

An HTTP request that loses its connection while waiting for headers can
already have reached the provider. Such a failure ends that input. A
provider that only implements `LlmSession::respond` can still use the
default adapter and must classify its own delivery failures conservatively.

## HTTP response limits

Inference expects `text/event-stream` on a successful response. Parameters
such as `charset=utf-8` are allowed. The default `SseLimits` allow 64 MiB
per turn, 120 seconds to the first recognized event and 120 seconds
between progress events. Comments, unknown events and empty deltas consume
the byte budget and leave the clock running. Waiting for the caller to
poll the next event does not consume provider time.

The one-shot HTTP client limits connection setup to 30 seconds and upload
through response headers to 120 seconds. Whole responses for account and
metadata requests have a 16 MiB and 60 second body limit. For inference
errors the limits are 64 KiB and 15 seconds. A failed or truncated read
of an error body stops automatic retries. Quota and credential denials take
precedence over a transient status or text that resembles a context error.

## Pool ownership

Google and OpenRouter sessions created by a provider client or its clones
share a Hyper connection pool. Each provider client owns its dialer and
account. Each request supplies its own current credentials. Hyper separates
origins. Switching Tokio runtimes replaces the cached pool, leaving
in-flight calls on their original runtime. Account and metadata calls use
the one-shot HTTP path and stay independent of inference admission.

Defaults in `http::Limits` admit 128 concurrent requests per client, with
16 concurrent connection attempts and 8 idle connections per origin.
Admission waits at most 30 seconds. Idle connections expire after 60 seconds.
The 120 second pooled header deadline includes checkout, connection and
upload. The request body limit is 64 MiB. Use `with_limits` on the provider
to choose HTTP and SSE limits. A zero idle capacity selects the one-shot
HTTP/1.1 control.

Hyper's automatic retry of cancelled requests is disabled. A completed SSE
turn returns its terminal event immediately. A background task can read
at most 16 KiB of remaining data for up to 50 ms to finish a reusable
connection. Dropping an unfinished stream drops the body immediately.

## HTTP version

HTTP/1.1 is the default. Set `http::Limits::prefer_http2` to offer HTTP/2
through TLS ALPN. The peer may still select HTTP/1.1. The original
`Dialer::dial` stays available for WebSocket upgrades and one-shot requests.
Custom dialers can implement `dial_with_alpn` to return their negotiated
version. Inspect the actual version in the attempt or `Streaming::version`.

On the first burst of calls to an origin, callers share the initial ALPN
checkout. They can start sending once the connection is available, before
the first model replies. An HTTP/2 caller that drops a response releases its
stream independently. The receive windows are 128 KiB per stream and
16 MiB per connection. No protocol error causes a second POST.

## Reusing input between turns

`LlmSession::respond_history` accepts a `history::Transcript` and the
same attempt budget as `respond_with`. Providers that only accept slices
keep working through the default adapter. A transcript owns its messages.
Appending preserves earlier contents. Truncation, replacement or cloning
a branch starts an independent revision. A caller with an arbitrary
slice still receives a value check of every reused message.

The Responses input cache retains a FIFO queue per unresolved tool ID.
A late result selects the matching call and can restore preceding
reasoning. Selection restarts at the earliest affected message. Changes
to the previous prefix replay the pairing rules. `InputCache::work`
reports compared, converted and reselected message counts.

WebSocket request snapshots share immutable pages of 64 items. Old
requests remain valid across edits. Continuations compare shared pages
by identity and other items by equality. Recording the completed output
keeps it separate from the previous input. A delta is a suffix view.
Low-level callers constructing `Body` can still use `Body::new` with a
vector. The public `input` field now takes `InputItems`. Convert a vector
with `.into()`, iterate without copying, or request a contiguous slice
with `.as_slice()`.
