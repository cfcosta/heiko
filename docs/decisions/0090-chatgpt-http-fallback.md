# 0090 · Optional HTTP fallback for ChatGPT plan inference

- Implemented for explicit use in `heiko-ai`, 2026-12-27.
- Amends the transport choice in [0002](0002-openai-websocket-only.md).
  The [sign-in and billing decision](0012-chatgpt-sign-in-only.md) still applies.

## Context

A network can serve ordinary HTTPS requests to the public Responses
endpoint while refusing the GET that upgrades to a WebSocket. The plan
supports a [streaming POST](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference)
with [specific constraints](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations).
Continuing on an established socket saves work and enables server-side
interruption on supported models. Sending an accepted request again
risks double billing and divergent tool calls.

## Decision

Keep `OpenAi::chatgpt` and the ChatGPT plugin on WebSockets. A library
consumer can choose `OpenAi::chatgpt_with_http_fallback`. This constructor
requires both public Responses endpoints. It binds the selected account,
model and plan to both transports. No private endpoint, redirect,
alternative provider or API billing is involved.

The opt-in client reserves each lane before connecting. Only the opening
handshake can authorize a change of transport. It must return one of
these explicit refusals.

- [405](https://www.rfc-editor.org/rfc/rfc9110.html#section-15.5.6)
  with a single `Allow` field permitting POST and excluding GET. The only
  other methods accepted in this field are OPTIONS and HEAD.
- [426](https://www.rfc-editor.org/rfc/rfc6455.html#section-4.2.2)
  with `Upgrade: websocket` and a valid list of supported WebSocket
  versions excluding version 13. A [bare 426](https://www.rfc-editor.org/rfc/rfc9110.html#section-15.5.22)
  is ambiguous.

Require one `Content-Length: 0`, no body and no conflicting authentication,
redirect, transfer encoding or retry headers. The WebSocket codec can
return as soon as it sees the headers. An empty read could otherwise
hide an error body that arrives later. Timeouts, TLS validation failures,
account restrictions, quota errors, a lost connection and errors in a
WebSocket frame never authorize a switch.

The refusal and the POST each consume an attempt. A caller that approves
each attempt with `AttemptBudget::observed` gets the original refusal.
Before the POST, validate plan access again and match the bearer against
the exact credential revision used by the upgrade. Diagnostics carry a
local counter. They omit the token and its digest. A changed grant or
token stops the call.

A completed fallback selects HTTP for 30 seconds for eligible sessions
on this client and its clones. HTTP calls during this interval do not
renew it. At expiry one caller probes WebSockets while others keep
using HTTP. Cancellation releases the probe. An independently constructed
client starts on WebSockets.

## The HTTP turn

Prepare a fresh `POST https://api.openai.com/v1/responses`. Use the same
plan fields, full input array, `store: false` and `stream: true`. Drop the
socket envelope, Lite markers and connection-only continuation ID.
Declare function tools as the first developer `additional_tools` input
item. Keep names, descriptions, strictness and argument schemas unchanged.
The opt-in client rejects an output token ceiling at session creation
because the plan cannot enforce one. A warm-up stays on WebSockets and
cannot turn into a billable HTTP generation.

- `HttpFallback::StandardOnly` preserves the Lite protocol on its socket.
- `HttpFallback::AllowLocalCancellation` explicitly accepts a full-input
  HTTP request for a Lite model. The request keeps parallel tool calls
  disabled. It loses Lite reasoning context and instant interruption.
  Dropping the stream cancels local reading. The model might continue
  generating on the server.

The decoder, usage accounting and event grammar are shared. Read
`AttemptBudget::history()` for transport changes. Pool statistics cover
WebSocket activity only.

## Verification and rollout

The loopback contracts in `crates/heiko-ai/tests/chatgpt_fallback.rs`
inspect upgrade and POST traffic, authentication changes, continuation,
tool definitions, failures, usage, request IDs and exact attempt counts.
A paused clock exercises cooldown expiry and cancellation. They cannot
establish live model or workspace policy. Before enabling this in any
plugin, verify the account's current model catalog, tool-call and result
round trip, pricing tier, cancellation and continuation with an authorized
plan on the public endpoint.
