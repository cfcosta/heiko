# Architecture

## Crates

```
heiko/
├── crates/
│   ├── heiko/               # the desktop app: composition root wiring heiko-ui with
│   │                        # every plugin's host half, including Luau (ADR 0030, 0069)
│   ├── heiko-ai/            # inference, HTTP and WebSocket pools, SSE, retry, cost
│   ├── heiko-agent/         # Agent, Run, loop, AgentTool + Plugin, typed results,
│   │                        # limits, sub-agents, forks, context estimate
│   ├── heiko-artifacts/     # content-addressed artifact store and byte-range pagination
│   ├── heiko-built-in-tests/# integration tests for built-in Luau plugins
│   ├── heiko-cbor-json/     # minicbor codecs for serde_json values as native CBOR
│   │                        # items; no heiko deps, so heiko-ui-client may use it
│   ├── heiko-clock/         # the host's clock and local days: agents' schedules,
│   │                        # Luau plugins' local time (ADR 0037, 0050)
│   ├── heiko-crdt/          # causal delta-state CRDTs, Eg-walker drafts, BLAKE3 Merkle trees,
│   │                        # canonical binary CBOR (ADR 0072)
│   ├── heiko-demo/          # scripted demo host and screens (`--demo`, `--open`)
│   ├── heiko-luau/          # Luau sandbox primitives shared by codemode and Luau plugins
│   ├── heiko-net/           # shared HTTP/TLS client utilities
│   ├── heiko-perf/          # where the time goes: timings, and stalls of the
│   │                        # interface's thread (docs/reference/performance.md)
│   ├── heiko-phone/         # Rune phone client (heiko-ui-rune + heiko-ui-state on Android)
│   ├── heiko-plugin/        # `heiko-plugin` CLI (`new`, `install`, `check`, `test`, `types`)
│   ├── heiko-plugins/       # built-in plugin registry helper
│   ├── heiko-remote/        # pairing, TLS identity, CBOR v4 wire protocol, durable outbox
│   ├── heiko-scripted/      # scripted model definitions shared by tests and demo
│   ├── heiko-store/         # runs, messages, fork transcripts: the types and the
│   │                        # Backend a Store is, with no database driver
│   ├── heiko-store-sqlite/  # the Backend on SQLite via sqlx, with migrations, and the
│   │                        # `heiko-sqlite` plugin (`heiko.store`, optional `plugin` feature)
│   ├── heiko-terminal/      # libghostty-vt terminal parser, plain text, styled snapshots;
│   │                        # no heiko deps
│   ├── heiko-terminal-pty/  # PTY command runner built on heiko-terminal
│   ├── heiko-testing/       # ScriptedModel, recorded-stream replay
│   ├── heiko-ui-data/       # pure UI data types shared across plugins and frontends
│   ├── heiko-ui-kit-rune/   # the design language on Rune: theme tokens, icons, fonts,
│   │                        # components, text field, marked-up text (ADR 0017, 0057)
│   ├── heiko-ui-plugin/     # UiPlugin, HostHalf, its Fold, the registry, extension
│   │                        # points (ADR 0017, 0030)
│   ├── heiko-ui-rune/       # the Rune interface shell: screens, plugins' views, desktop
│   │                        # and phone rendering, headless screen runner
│   ├── heiko-ui-state/      # toolkit-free UI state, view models, CRDTs, headless
│   │                        # workspace, and phone remote state machine (ADR 0013, 0046)
│   ├── heiko-ui-tree-rune/  # declarative plugin UI tree renderer on Rune
│   ├── heiko-ui/            # the computer's side: the host that runs agents, the
│   │                        # phone server, onboarding's sign-ins
│   ├── evals/               # end-to-end agent evaluations (4 crates)
│   └── plugins/             # Rust plugins: single crates with `default = ["host"]`, or
│       │                    # interface + `-host` pairs where multiple crates share the UI
│       │                    # half (ADR 0030) — 48 workspace packages total
│       ├── heiko-agents/               # scheduled and background agents (`default = ["host"]`)
│       ├── heiko-chatgpt/              # ChatGPT plan provider (`heiko.provider`)
│       ├── heiko-codemode{,-host}/     # Luau scripts calling tools and the decider
│       ├── heiko-decide/               # TypeSafe System One decider client and key store
│       ├── heiko-direnv/               # agent commands in the repository's direnv environment
│       ├── heiko-google/               # Google AI provider (`heiko.provider`)
│       ├── heiko-luau-plugins{,-host}/ # Luau plugin runtime, Elm/coroutine host, packages
│       ├── heiko-mcp/                  # MCP servers' tools (rmcp), the Servers page (`default = ["host"]`)
│       ├── heiko-openrouter/           # OpenRouter provider (`heiko.provider`)
│       ├── heiko-phones/               # phone pairing page and server controls
│       ├── heiko-tools{,-host}/        # read, exec_command, write_stdin, edit, grep, bwrap sandbox
│       └── heiko-vcs/                  # version control on jj-lib, landing queue, pushes (`default = ["host"]`)
├── plugins/                 # built-in Luau plugins loaded at startup (ADR 0050, 0051, 0056)
│   ├── heiko-ask/           # agent questions panel in the composer's place
│   ├── heiko-compaction/    # emergency overflow + idle-cache compaction backstop
│   ├── heiko-github/        # GitHub sign-in, repository listing, pull requests
│   ├── heiko-issues/        # a project's issues, the runs on each, the moves runs propose
│   ├── heiko-memory/        # SQLite-backed hierarchical chronological memory (OptMem)
│   ├── heiko-notify/        # desktop notices while heiko is in the background
│   ├── heiko-skills/        # loads instructions from `~/.agents/skills` + Tantivy search
│   ├── heiko-std/           # shared Luau helper library
│   ├── heiko-suggestions/   # composer next-run suggestions
│   ├── heiko-titles/        # run title generation
│   └── heiko-todo/          # per-chat working checklist above the composer
└── docs/
```

Dependency direction:

- `heiko-agent` depends on `heiko-ai` and `heiko-store`, which has no
  database driver: the agent loop and the plugins build while
  `heiko-store-sqlite` compiles SQLite. `heiko-store-sqlite` without its
  optional `plugin` feature depends only on `heiko-store`; with `plugin`
  enabled it exposes `SqliteUi` and `SqliteHost` (plugin ID
  `"heiko-sqlite"`), which fills the `heiko.store` slot for the host.
- `heiko-testing` depends on `heiko-ai`.
- `heiko-ui-kit-rune` depends on Rune and `heiko-ui-data`.
- `heiko-terminal` depends on no heiko crate. `heiko-terminal-pty` adds the
  PTY command runner (`heiko-tools-host` uses it to run commands under a
  pseudo-terminal), while `heiko-ui-tree-rune` renders
  styled terminal snapshots ([0010](decisions/0010-terminal-rendering.md),
  [0038](decisions/0038-commands-run-in-the-background.md)).
- `heiko-ui-state` holds toolkit-free workspace state, view models, CRDTs,
  and the phone remote driver without depending on Rune or any concrete
  plugin crate. `heiko-ui-rune` renders `heiko-ui-state` on Rune (for both
  desktop and `heiko-phone`). `heiko-plugins` lists the built-in plugins' UI
  halves without their host halves ([0030](decisions/0030-host-halves-are-crates.md)).
- `heiko-ui` is the computer host (running agents, phone server, onboarding)
  driving `heiko-ui-state` through the plugin registry without naming concrete
  plugin crates.
- `heiko`, the desktop binary, is the composition root: it wires `heiko-ui`,
  `heiko-ui-rune`, and `heiko-plugins` with every plugin's host half
  (`heiko-*-host` crates and `host` features, including Luau). `heiko-phone`
  depends on `heiko-ui-rune` and `heiko-ui-state` without host halves.
- Plugins, under `crates/plugins/`, depend on `heiko-agent` (and
  `heiko-ai` for message types). Core crates never depend on a plugin
  ([0006](decisions/0006-plugin-crates.md)). Each plugin brings its own
  UI through `heiko-ui-plugin`, and has no headless form
  ([0017](decisions/0017-plugins-bring-their-ui.md)). Its agent half
  publishes records of one enum, and its state folds them (`Fold`), live
  and from history alike.

## Projects and repositories

A **project** is what the sidebar's switcher selects
([0075](decisions/0075-projects-an-inbox-issues-and-runs.md)). It has an
id that a new name keeps, a name, and one or more **repositories**, the
first its home. Every repository belongs to exactly one project.

- The host keeps them in `projects.json` (`host/config.rs`,
  `ProjectList`): the projects, the repositories, which projects are
  open, and the closed chats. Loading settles the list, so the rule
  above holds whatever the file says.
- A project is the scope of every plugin's data, settings copy, pages
  and store (`points::AtProject`, `HostHalf::project_data`, one database
  per plugin and project). The page parameter `project` carries its id.
- A repository keeps what is its own: its checkout and trunk, which
  mirrors the forge's default branch (ADR 0077). It has no main run
  (ADR 0076). Cloning and updating work on one repository.
- A run belongs to a project and records the repositories it works in,
  its home first (`HostRecord { project, repos }`). The interface takes a
  run's project from where its home repository is now, so a repository
  that moves to another project takes its runs along.
- A run has every repository of its project mounted in its workspace,
  as `<run-ws>/<repo-name>/` (ADR 0076), and reaches each one's files
  there. A sub-agent works in its caller's repository.
- A fork lands on its parent in every repository it changed at once
  (`Host::land_all_atomic`); one that would conflict lands in none. A
  top-level run lands nowhere: it ships a pull request per repository
  it changed (ADR 0077).
- Each open project also maintains an always-on integrated workspace on
  disk at `<data>/projects/<project-id>/workspace/<repo-name>/`
  (`Head::Megamerge(ProjectId)`, [0078](decisions/0078-always-on-project-megamerge-workspace.md)),
  merging all non-excluded active and in-review top-level runs above
  read-only local `main` and surfacing conflicts, drive-by local edits
  (_Move to run_ / _Start new run_), and the combined diff on the
  top-level **Workspace** screen.
- The catalog (`heiko-ui-state/src/catalog.rs`) carries the projects
  and the repositories to every interface, the phone's too. A removed
  project or repository stays in it, marked hidden: its runs leave the
  sidebar and search, and History still names them.
- One of heiko's own repositories (an agent's, the plugins repository)
  is a project of that one repository, which the switcher leaves out.
- The jj working copy heiko keeps of a repository is its **checkout**
  (`heiko_vcs::Checkout`).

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
  The Rune UI thread only draws and sends requests; the host answers on its
  tokio runtime and pushes what changed. jj-lib runs in
  `spawn_blocking`, one job at a time per workspace or repository,
  under an async lock.
- **Each run is a tokio task.** A run owns:
  - a `CancellationToken`;
  - a bounded event channel;
  - a steering queue.
- **Tools run in parallel within a batch** (`join_all`).
  - Tool futures are not dropped to cancel them. Each tool receives the
    run's token and observes it itself.
  - Only provider streams are dropped inside `select!`.
- **Plugins and event subscribers are awaited in order.** A slow
  subscriber applies backpressure to its run and to no other run.
- **MCP servers belong to the host, not to a run.** heiko-mcp keeps
  them on the host, where every run that reaches a server shares its
  connection; they close when the host goes
  ([mcp.md](reference/mcp.md)).
- **Store access:**
  - all writes go through one writer connection;
  - reads use a read-only pool;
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
