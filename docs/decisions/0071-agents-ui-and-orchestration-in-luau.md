# 0071: Agents Tools, UI Primitives, and Orchestration in Luau

## Status

Accepted — Phase 1 implemented; Phase 2 (migrating the 2,510-LOC `heiko-agents` UI views and offline demo fixtures) staged behind the primitives introduced here.

> [0091](0091-agent-workspaces.md) supersedes the background trigger
> design below. Agent programs no longer install direct HTTP polls,
> SSE subscriptions or WebSocket streams.

## Context

`heiko` aims for a small, rock-solid Rust core and a large collection of forkable, user-malleable Luau plugins (ADR 0050, ADR 0066, ADR 0068, ADR 0070). After ADR 0070 moved pure autonomous-agent policy (`next_due`, `validate_plan`, `decide_delivery`, `format_batch`, `hops_of`) into `plugins/heiko-agents-policy`, three clusters of product policy and presentation still lived in Rust:

1. **Sub-agent orchestration wording and limits** (`heiko-ui/src/host/sub_agents.rs` and `heiko-sub-agents`): main-chat prompt, `MAX_RUNNING`, `spawn` tool descriptions, and landing/forwarding report templates.
2. **Autonomous-agent tools** (`crates/plugins/heiko-agents-host/src/tools.rs`, 559 LOC): the 7 tools (`notify`, `ask`, `pending_asks`, `agent_send`, `schedule`, `scheduled`, `unschedule`) exposed only inside autonomous-agent repositories.
3. **Autonomous-agent UI** (`crates/plugins/heiko-agents/src/ui/*`, ~2,510 LOC): Overview page, New Agent form, inspector panel, notices/questions, banners, sidebar kind section, waiting alerts, and slash commands.

Meanwhile, the Luau plugin platform lacked a small, general set of primitives required to host both the agent tools and any future repository-kind UI plugin:

- `ui.ago(id, at)` (`Node::Ago`, already decoded in `embed.rs` but missing from `heiko.luau`).
- `env.run.repo_kind` and declarative `repo_kinds = { "agent" }` scoping so agent-only tools do not collide with `heiko-ask` / `heiko-schedule` in ordinary repositories.
- A host control bridge (`services::names::AGENTS`, `uses = { agents = true }`, `cmd.agents.*`) separating autonomous-agent OS/network mechanics (bwrap sandbox, ticker, SSE/WS streams, MCP resource watches, HTTP/MCP polls, `jj` trunk registry, encrypted secrets) from user-facing tool schemas, wording, and UI.
- Five Luau UI extension points (`REPO_KIND`, `KIND_ROW_END`, `KIND_ROW_LINE`, `WAITING`, and app-backed `STATUS`).

## Decision

1. **Keep the hard OS/network runtime in Rust (`heiko-agents-host`)**: `bwrap` sandboxing, background ticker, long-lived SSE/WebSocket streams, MCP resource watches, HTTP/MCP pollers, `jj` trunk watcher, encrypted secret storage, and `KindHost` repository registration stay in Rust.
2. **Expose a typed `AgentsControl` service (`services::names::AGENTS`) and `cmd.agents.*` Luau bridge** gated behind `uses.agents` (analogous to `Conversations` / `uses.chats` / `cmd.chats.*`).
3. **Add `ui.ago(id, at)`, `env.run.repo_kind`, `repo_kinds` scoping, and the 5 Luau UI points (`REPO_KIND`, `KIND_ROW_END`, `KIND_ROW_LINE`, `WAITING`, app-backed `STATUS`)** to `heiko-luau-plugins` and `heiko-luau-plugins-host`.
4. **Phase 1 — Move the 7 autonomous-agent tools into `plugins/heiko-agents`** (`repo_kinds = { "agent" }`, `uses = { agents = true }`), deleting `crates/plugins/heiko-agents-host/src/tools.rs` so users can customize agent tool prompts, schemas, and output formatting directly in Luau.
5. **Phase 2 (Follow-up) — Move `heiko-agents` UI views and offline `heiko-demo` screens into `plugins/heiko-agents`** using the primitives landed in Phase 1, keeping `heiko-agents` as a minimal shared wire-type & `KindHost` crate.

## Consequences

- Autonomous-agent tool descriptions, schemas, and formatted answers are now forkable and hot-reloadable in `plugins/heiko-agents`, with zero Rust compilation.
- All user-facing `Node` variants (including `Node::Ago`) and repository-kind chrome points (`REPO_KIND`, `KIND_ROW_END`, `KIND_ROW_LINE`, `WAITING`, app-backed `STATUS`) are reachable from Luau plugins and tracked in `parity.rs`.
- `heiko-agents-host` shrinks by ~560 LOC while retaining full safety guarantees for sandboxing, secrets, and background I/O.
