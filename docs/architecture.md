# Architecture

## Owners, sessions and checkouts

A person works with named agents: `ceo`, which heiko creates, and the ones
hired after it ([0094](decisions/0094-every-conversation-is-with-an-agent.md)).
Every session and local issue belongs to one agent. A session may also have
one checkout.
Two agents can work on the same repository without sharing an issue tracker,
a conversation or a working copy. Closing the conversation leaves the
registration and its work intact.

| Object                   | Lifetime and source of truth                                                                                                                             |
| ------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Owner                    | `heiko-identity::OwnerId` identifies an agent. `heiko-agents::roster` resolves the current name, purpose and grants.                                     |
| Session                  | `SessionOrigin` records the agent, and the checkout of a change. The host resolves that identity again when resuming a stored session.                   |
| Repository               | The host lists repositories in `repositories.json`. A checkout supplies the working directory and VCS operations for that change.                        |
| Local issue              | `heiko-issues` stores it under its owner. A handoff files work in the recipient's tracker. GitHub issues and PRs have separate identities.               |
| Chat of an app           | One log per app. Each agent answers from its own session, `SessionOrigin::App`, and hears what was said since its last answer.                           |
| Agent workspace          | The name in `workspaces/` points to `homes/<agent-id>/`. The host opens files by identity. A new agent can reuse a former name without inheriting files. |
| Published program or app | The registry selects a tested, immutable Luau archive. An app's data and current view are committed together. Apps belong to no agent.                   |

`heiko-ui/src/host/entering.rs` builds the session's capabilities from
the owner and work request. A session without a checkout has a private
working directory under `runs/`. Its ordinary file edits stay with the
session. The [agent workspace](decisions/0091-agent-workspaces.md) holds
the agent's durable programs, skills and brief. App sources are in one
folder that [all agents share](decisions/0096-apps-belong-to-no-agent.md).
An agent can read a draft, save an edit and publish it across separate sessions.

MCP server definitions come from [Heiko's settings](reference/mcp.md).
The host grants a named agent only the selected servers. A checkout
cannot add servers. An app view has no ambient access to any
tools, and an MCP server needs the person's permission for each app. The person pressing a button and the host deciding which
operation that button represents are separate steps.

## Where changes belong

| Layer                                             | Responsibility                                                                                                                                                 |
| ------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `heiko`                                           | Compose the desktop host, Rune client, built-in plugins and phone bridge.                                                                                      |
| `heiko-ui`                                        | Resolve owners and repositories, prepare sessions, route messages, enforce scope and publish host updates.                                                     |
| `heiko-agent`, `heiko-ai`                         | Run the agent loop, stream provider responses, call tools and account for limits. `heiko-store` describes the storage API. `heiko-store-sqlite` implements it. |
| `heiko-ui-plugin`                                 | Shared typed contracts for host services, tools, extension points and client surfaces.                                                                         |
| `heiko-ui-state`, `heiko-ui-rune`                 | Reduce events into toolkit-independent state, then render the desktop or phone client with Rune. `heiko-ui-client-luau` hosts the client in `client/default/`. |
| `heiko-phone`, `heiko-remote`                     | Pair the Android client and mirror the computer's catalog and runs. The computer executes app code and commits changes.                                        |
| `crates/plugins/heiko-agents`                     | Register agents, deliver messages and work, schedule events, test and activate programs, and serve the apps with their chats.                                  |
| `crates/plugins/heiko-codemode`                   | Let models compose available tools in Luau and call bounded recursive inference. A helper does not acquire a writable checkout.                                |
| `crates/plugins/heiko-luau-plugins`, `heiko-luau` | Load regular plugins, compile authored modules, run Luau in a sandbox and provide the SDK.                                                                     |
| `plugins/`                                        | Shipped Luau capabilities, including local issues, memory, skills and named-agent authoring tools. `built-in.toml` lists the enabled packages and defaults.    |

The desktop binary wires each plugin's host half to its interface.
`heiko-plugins` supplies the UI registry on desktop and phone. The
phone can render the interface without importing the desktop's host
implementations. See [plugin boundaries](decisions/0030-host-halves-are-crates.md)
and [client surfaces](decisions/0089-plugins-own-their-client-surfaces.md).

## Data flow for one turn

```
Agent::start(input, &store)
  └─ Run task
       ├─ store: INSERT runs (status = running)
       ├─ lane = pool.open_lane(affinity)            # the conversation's socket
       └─ loop
            ├─ transcript: kept in memory; fork ancestors loaded once at start
            ├─ body = session fields (built once) + InputCache(transcript)
            ├─ lane.create(body)                     # delta rule: suffix + previous_response_id
            │    └─ response.* events → AssistantEvent stream → RunEvent (plugins awaited)
            ├─ tool calls? prepare sequentially → execute in parallel → results in source order
            ├─ store.append_turn(messages, usage)    # one write transaction
            ├─ limits / cancel / steering checks
            └─ compaction threshold? summarize → compaction record → next turn is a full resend
       └─ store: UPDATE runs (status, result)
```

## Concurrency model

- **Share a provider client across runs for one account.** Clones share
  admission limits, a connection pool and a retry allowance. Google
  Interactions and OpenRouter stream SSE on pooled HTTPS connections.
  ChatGPT uses a [plan sign-in](decisions/0012-chatgpt-sign-in-only.md)
  and WebSockets by default. [Decision 0090](decisions/0090-chatgpt-http-fallback.md)
  describes the opt-in fallback.
  - A ChatGPT run has one lane. Only one response can be in flight per
    connection. A second simultaneous request on a lane receives a local
    error. Different lanes run concurrently.
  - The prompt cache lives on the connection, so a lane takes one that
    already serves its conversation, or for a fork's first request its
    parent's, before any other free one or a new one
    ([0022](decisions/0022-the-prompt-cache-follows-the-connection.md),
    `docs/reference/openai-websocket.md`, "Connection pool").
- **Nothing blocks outside `spawn_blocking`**
  ([0028](decisions/0028-async-all-the-way-blocking-only-in-spawn-blocking.md)).
  The host answers UI requests on its
  tokio runtime and pushes what changed. jj-lib runs in
  `spawn_blocking`, one job at a time per workspace or repository,
  under an async lock.
- **Each run is a Tokio task.** Its resources include
  - a `CancellationToken`,
  - a bounded event channel and
  - a steering queue.
- **Tools run in parallel within a batch** (`join_all`).
  - Tool futures are not dropped to cancel them. Each tool receives the
    run's token and observes it itself.
  - Only provider streams are dropped inside `select!`.
- **Plugins and event subscribers are awaited in order.** A slow
  subscriber applies backpressure to its run and to no other run.
- **The host manages MCP connections.** heiko-mcp keeps
  them on the host, where every run that reaches a server shares its
  connection. They close when the host goes
  ([mcp.md](reference/mcp.md)).
- **Store access**
  - all writes go through one writer connection,
  - reads use a read-only pool and
  - each turn costs one write transaction.

## I/O boundary

The protocol logic in `heiko-ai` does no I/O. It is written as plain state
machines that take events and return actions:

- **`ws::proto`** holds the lane and pool state: the delta rule, the
  continuation per lane and per connection, one lane per connection,
  which connection a lane takes (conversation affinity), connection
  age, and the recovery ladder. Its inputs are events such as "request
  submitted", "frame received", "connection closed", "timer fired" and
  "cancel". Its outputs are actions such as "send this frame", "open a
  connection", "close this connection", "emit this event" and "set this
  timer". It never reads a clock; the current time is part of each
  input.
- **`responses`** turns transcripts into input items, and `response.*`
  frames into `AssistantEvent`s. It is pure too.
- **`ws::io`** runs a driver for the pool and one I/O task per socket.
  Bounded channels carry commands, batches of ready frames and output.
  Each response reserves space for its terminal event. A slow reader
  cannot make the driver wait for that run.
- **`Connector`** opens a stream and returns the authenticated upgrade
  request for that dial. Simulations can supply their own stream.
- **`http::Client`** owns admission, TLS via a `Dialer`, and an HTTP pool.
  It defaults to HTTP/1.1 and can negotiate HTTP/2. OAuth and metadata
  use separate one-shot connections. **`sse::SseTurn`** maps provider
  events to the same response grammar and stops at a validated terminal.
- **`retry::AttemptBudget`** follows one input across transports. Both
  the runner and the transport must have evidence that repeating a
  request is safe. A changed input after compaction starts a new budget.
- **`history::Transcript`** keeps a stable prefix identity while a run
  appends messages. The provider can reuse conversion work even when
  it has to send the full conversation.

See the [transport guide](../crates/heiko-ai/README.md) for defaults and
[testing](reference/testing.md) for the simulated and real loopback peers.

## Why the WebSocket shapes the design

The Responses WebSocket keeps the previous response in connection memory,
so a turn only needs to send new input. That holds only while the rest of
the request stays identical. So:

- **Instructions, tools and reasoning settings are fixed per run.**
  `Agent` values are immutable once built.
- **A fork starts a new chain.** Its first turn is a full resend of the
  inherited transcript.
- **Compaction breaks the chain on purpose.** The turn after it is a full
  resend.
- **Cancellation keeps or drops the chain explicitly.** It closes or
  resets the lane's continuation; it never leaves the chain stale.

## Mapping from pi

| pi (TypeScript)                                    | heiko-agent (Rust)                                                 |
| -------------------------------------------------- | ------------------------------------------------------------------ |
| `pi-ai` `AssistantMessageEvent` + shared `partial` | `heiko_ai::event::AssistantEvent` (owned deltas) + `Accumulator`   |
| `openai-responses-shared.ts`                       | `heiko_ai::responses`                                              |
| `openai-codex-responses.ts` WebSocket cache        | `heiko_ai::ws` (plan endpoint, one lane per connection)            |
| `pi-agent-core` `Agent` / `agentLoop`              | `heiko_agent::agent::Agent` / `Run`                                |
| `AgentTool.execute(id, params, signal, onUpdate)`  | `AgentTool::call(args, ToolCtx { cancel, updates })`               |
| `beforeToolCall` / `afterToolCall` / listeners     | `PluginRun` (`before_tool` / `after_tool_result` / `on_event`)     |
| steering queue                                     | `Run::steer`                                                       |
| follow-up queue                                    | not ported (start another run)                                     |
| JSONL session tree                                 | `runs` + `messages` tables; forks via `parent_run_id` / `fork_seq` |
| compaction (`coding-agent/src/core/compaction`)    | `heiko-compaction` (a plugin)                                      |
| faux provider                                      | `heiko_testing::scripted::ScriptedModel`                           |
| built-in tools                                     | `heiko-tools-host`                                                 |
