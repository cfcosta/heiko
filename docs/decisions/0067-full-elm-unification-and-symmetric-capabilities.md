# 0067: Full Elm unification and symmetric capabilities

- Status: accepted. Amends [0056](0056-actor-and-command-model-for-luau-plugins.md) and [0050](0050-luau-plugins-reach-everything.md).
- Date: 2026-11-29

## Context

ADR 0056 introduced the actor-and-command (Elm) model for Luau plugins: every
effect a hook performs is data returned via `heiko.await(cmd)` or queued via
`heiko.give(cmd)` and executed outside the VM by the host.

However, several pre-Elm patterns and capability asymmetries remained:

1. **Flat `cmd.tool` op namespace.** `heiko.cmd.tool(name, args)` emitted
   `{ op = name, args = args }` directly into the same flat op namespace as
   host commands (`store_get`, `http`, `infer`, `time_local`, etc.), requiring
   a fragile `OPS`/`OP_PREFIXES` blocklist in Luau and causing `heiko_test.luau`
   to mix built-in mocks (`infer`, `measure`, `archive_*`) into `spec.tools`.
2. **Per-hook `Reach` asymmetries.** Seven separate `impl Reach` structs
   (`NoReach`, `ActionReach`, `ModelReach`, `DesktopReach`, `RunReach`,
   `ToolReach`, `WithFiles`) meant the same `uses.*` declaration worked in some
   hooks and silently failed in others (e.g., `on_event` got `NoReach`;
   `app_action`, `repo_action`, and `action` lacked `infer`; `jobs` and `slots`
   lacked `decide`; `ModelReach::infer` dropped refusal `reason` on
   `StopReason::Length`).
3. **Stale `env` in `view()`.** `Mailbox` cached a static `env` snapshot in a
   mutex updated only at hook entry (`set_draw_env`), so draws after `await`
   resumption, concurrent hooks, idle-run actions, or journal replay saw stale
   `env.now`, `env.run.turn`, `env.settings`, or missing `now`/`models`.
4. **Six pre-Elm sentinel return-value protocols.** `heiko.start_chat`,
   `heiko.steer_chat`, `heiko.allow`, `heiko.ask`, `heiko.answer`, and
   `heiko.interface` returned magic sentinel tables (`heiko_chat`,
   `heiko_allow`, `heiko_ask`, `heiko_answer`, `heiko_interface`) intercepted
   post-hoc by Rust (`chats::follow`, `ask_first`, `ask_form`, `forms::answered`,
   `validate_interface`), forcing awkward `"then"`/`"action"` callback splits
   instead of sequential `heiko.await(...)` / `heiko.give(...)`.
5. **Test-harness drift.** `heiko_test.luau` lacked first-class fakes for
   single-shot `infer`, `measure`, and `archive_*`, omitted `uses.tools`,
   `uses.secrets`, and write-root checks, dropped `now.ms` in `run:at`, and
   did not roll back `model` when a `given` command failed.

## Decision

Make a **clean break** (zero legacy compatibility shim), migrating all shipped
built-in Luau plugins, skills, and tests in lockstep:

- **Dedicated `tool_call` op for `cmd.tool`.** `heiko.cmd.tool(name, args)`
  emits `{ op = "tool_call", args = { name = name, args = args } }`. On the
  host, `"tool_call"` validates `uses.tools` and dispatches strictly through
  `Reach::call_tool`, eliminating any possibility of colliding with built-in
  host commands (`store_*`, `http`, `infer`, etc.).
- **Symmetric `Reach` strictly by `uses.*`.** Unify host reach into a
  composable `HostReach` carrying whatever host services exist in the call
  context (`model`, `decide`, `files`, `tools`, `transcript`, `measure`,
  `archive`, `desktop`, `chats`, `allows`, `forms`, `interface`) and gate every
  command uniformly by `declaration.uses.*`. `Registry` holds the host
  `Decider` so jobs, slots, and actions can use `uses.decide` and `uses.infer`;
  `on_event` receives the run's full `HostReach`. `ModelReach`/composable infer
  preserves refusal `reason` (including `"length"` on `StopReason::Length`).
- **Live `env` provider in `Mailbox::drawing`.** Replace the frozen `Mutex<Value>`
  env snapshot in `Mailbox` with a live `Arc<dyn Fn() -> Value + Send + Sync>`
  provider evaluated at every post-step `view()` draw, supplying current `now`,
  `run` (including live `turn`), `settings`, and `models` across awaits,
  concurrent hooks, actions, and journal replay.
- **Retire sentinel protocols into typed `heiko.cmd.*` commands:**
  - `heiko.cmd.chats.start(chat)` and `heiko.cmd.chats.steer(chat)` (gated by
    `uses.chats`, returning `{ run = ... }` directly from `heiko.await` without
    `"then"` callback indirection).
  - `heiko.cmd.allow({ title, text })` (awaited directly inside a tool call,
    returning `{ allowed, reason }` without splitting into a second action).
  - `heiko.cmd.ask({ questions })` and `heiko.cmd.answer({ call, answers?, declined? })`
    (awaited directly inside a tool call and answered via command from UI
    actions without splitting into an `"answered"` callback action).
  - `heiko.cmd.interface(action, args)` (validated against
    `allows_interface_action` at command execution time and collected into
    `ActionDone.interface` / `ActionDone.interfaces`).
  - `heiko.reply(text, data)` remains a pure data-shaping helper (ADR 0064)
    splitting tool text from step-card data rather than an effect protocol.
- **Align `heiko_test.luau` with the host.** Add first-class `spec.infer`,
  `spec.measure`, `spec.archive`, `spec.chats`, `spec.allow`, `spec.ask`, and
  `run.interfaces` / `run.chats` / `run.answers` fakes; enforce `uses.tools`,
  `uses.secrets`, `$secret` markers, and per-root write scope; preserve `now.ms`
  in `run:at`; and roll back the actor model when a `given` command fails.

## Consequences

- Every Luau plugin effect uses one uniform Elm command protocol (`heiko.await`
  / `heiko.give` + `heiko.cmd.*`), making plugins shorter, strictly sequential,
  and straightforward to test.
- Tool names can never shadow or invoke internal host commands.
- A plugin's `uses.*` declaration is the single source of truth for what it can
  reach across all hook kinds.
- `view()` always observes fresh `env` values, eliminating stale timestamps and
  missing fields after awaits or replay.
