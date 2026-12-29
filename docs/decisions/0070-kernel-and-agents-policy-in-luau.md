# 0070. Kernel and `heiko-agents` Policy in Built-In Luau Plugins

Date: 2026-11-29
Status: Accepted

> [0091](0091-agent-workspaces.md) supersedes the background trigger
> design below. Agent programs no longer install direct HTTP polls,
> SSE subscriptions or WebSocket streams.

## Context

ADRs 0066–0069 established a forkable, fail-closed built-in Luau ecosystem
(ADR 0066), unified the Elm command protocol and symmetric `Reach` matrix
(ADR 0067), lifted Luau agent and UI expressiveness limits (ADR 0068), and
cleaned up Rust core boundaries and god-files (ADR 0069).

With a clean, decoupled Rust kernel in place, we audited the remaining product
policy still living in `heiko-ui`, `heiko-ui-remote`, and `heiko-agents-host`
to determine what belongs in forkable built-in Luau plugins versus what is
genuinely OS/network/storage/UI-shell infrastructure that must stay in Rust.

### Audit Findings

1. **`AGENTS.md` instruction loading (`heiko-ui/src/host/instructions.rs`, 176 lines):**
   Pure policy (file name, 32 KiB UTF-8 truncation limit, heading/framing).
   `LuauPlugins::start` already supplies `uses.files = { "workspace" }` and
   `heiko.start({ instructions = ... })`. Zero new Rust host hooks are needed.
2. **Pull Request & Push workflows:**
   - GitHub API, OAuth device/PAT sign-in, and push-refused diagnostics are
     already implemented in `plugins/heiko-github` (1,429 lines).
   - `heiko-ui/src/host/push.rs` (121 lines) is pure `jj-lib` transport and
     `heiko.forge` dispatch, and `heiko-ui-remote`'s PR/push screens are native
     GPUI + phone-mirrored layouts over `HostUpdate::{PullRequest, Pushed}`.
   - **Movable policy:** `heiko-ui/src/host/pull_request.rs` embeds ~120 lines
     of PR draft synthesis policy (branch slugging, 72-char title normalization,
     test-count extraction, summary/body templates, default `draft` and
     `keep_pushing` flags).
3. **Reasoning timer (`heiko-ui-remote/src/workspace/reasoning.rs`, 88 lines):**
   Reasoning effort selection is already 100% in `plugins/heiko-reasoning`.
   The remaining 88 Rust lines are a 1 Hz GPUI stopwatch and host-to-phone
   `HostUpdate::Reasoned` clock sync that must fire strictly before
   `RunEvent::TextDelta`. There is no product policy here.
4. **Setup steps:**
   Plugin setup steps are already Luau-first via `points::SETUP` (used by
   `plugins/heiko-github` and `plugins/heiko-memory`). The remaining Rust code
   (`setup.rs`, `workspace/onboarding.rs`, `ui/screens/setup.rs`) is the kernel
   onboarding shell (`Welcome`, `Repos` picker/cloner, `Ready`) and GPUI
   diagrams.
5. **`heiko-agents` / `heiko-agents-host`:**
   - Hard OS/network/storage primitives must stay in Rust: `bwrap` sandboxing,
     long-lived SSE/WS streams, MCP resource watches, out-of-run HTTP/tool
     polls, `jj` trunk registry + `LuauPackages` testing, `heiko-artifacts`
     grants, SQLite token counting, and per-agent `SecretStore`.
   - **Movable policy:** Schedule parsing & next-due calculation
     (`schedule.rs`), self-scheduled plan validation (`agents/scheduled.rs`),
     event coalescing window + retry backoff + daily token cap gating
     (`agents.rs`), event batch formatting & summary (`event.rs`, `agents.rs`),
     and agent-to-agent ping-pong hop limits (`agents/talk.rs`) are pure
     orchestration policy (~1,200 lines) with no OS/network dependency.
   - `heiko-agents/src/ui/*` (~2,515 lines) and `tools.rs` (553 lines) require
     five new Luau UI extension points (`STATUS`, `REPO_KIND`, `KIND_ROW_END`,
     `KIND_ROW_LINE`, `WAITING`), agent-scoped secret inputs, and an agent
     control bridge; moving them is deferred to a dedicated follow-up ADR
     (0071) rather than bloating the UI contract in this phase.

## Decision

1. **Move `AGENTS.md` loading into `plugins/heiko-agents-file`:**
   - Add `plugins/heiko-agents-file` as the first entry in `plugins/built-in.toml`
     so `plan.instructions` and `input.prefix_tokens` include `AGENTS.md` before
     `heiko-reasoning` and all other Luau plugins run `start`.
   - Read `AGENTS.md` via `cmd.files.read("AGENTS.md", { limit = 32772, lossy = true })`
     and trim on an exact UTF-8 character boundary at 32 KiB (`32 * 1024`),
     matching the prior Rust implementation byte-for-byte.
   - Remove `RepoInstructions` from `heiko-ui/src/host/hosted.rs` and retire
     the hardcoded Rust `AGENTS.md` loader. Users can now fork
     `heiko-agents-file` to load additional files, change truncation limits, or
     disable repo instructions.

2. **Extract PR draft composition into `heiko.pr-draft` + `plugins/heiko-pr-draft`:**
   - Add `heiko_ui_plugin::pr_draft` defining `PR_DRAFT: Slot<dyn PrDraft>`,
     `PrDraftInput`, and `PrDraftOutput`, filled by `heiko-luau-plugins-host`
     using `ModelReach` (so user forks can opt into `uses.infer = true` for
     LLM-authored PR titles and bodies).
   - Ship `plugins/heiko-pr-draft` as a forkable built-in Luau plugin
     implementing the default branch slug, title normalization, test-count
     extraction, summary/body template, and default flags.
   - Update `Host::prepare_pull_request` to delegate draft creation to
     `heiko.pr-draft`, failing closed if no active plugin fills the slot.

3. **Extract `heiko-agents` orchestration policy into `heiko.agent-policy` + `plugins/heiko-agents-policy`:**
   - Add `heiko_ui_plugin::agent_policy` defining
     `AGENT_POLICY: Slot<dyn AgentPolicy>` covering:
     - `next_due`: schedule parsing (`every`, `at`, `days`) and next-firing
       timestamp calculation using host-supplied `heiko-clock` local calendar
       anchors (`utc_offset`, `day_midnights`, `day_weekdays`) so DST and
       arbitrary timezone offsets stay exact without duplicating OS timezone
       rules in Luau.
     - `validate_plan`: self-scheduled plan validation (`name`, `note`,
       schedule bounds, max scheduled limit, declared-trigger collision).
     - `decide_delivery`: coalescing window, retry backoff, pause, active-run,
       and daily token cap gating (returning delivery boolean, status, cap, and
       retry delay).
     - `format_batch`: `[events · N · span]` message formatting, inline data
       truncation, delimiter escaping, and human `heard` summary.
     - `hops_of`: agent-to-agent message hop counting and `MAX_HOPS` guard.
   - Ship `plugins/heiko-agents-policy` as a forkable built-in Luau plugin
     implementing all five policy functions with Luau Hegel property tests.
   - Delegate `heiko-agents-host` scheduling, delivery gating, batching, and
     hop checks to `heiko.agent-policy` and delete `heiko-agents-host/src/schedule.rs`.
   - **Fail-closed enforcement:** If `heiko-agents-policy` is disabled, broken,
     or returns an error, `heiko-agents-host` refuses to deliver turns rather
     than falling back to ungated delivery, preserving daily token cap safety.

4. **Keep pure transport, GPUI shell, and OS primitives in Rust:**
   - Retain `workspace/reasoning.rs`, `host/push.rs`, the kernel onboarding
     shell, and `heiko-agents-host`'s OS/network/storage primitives in Rust.

## Consequences

- Users can inspect, fork, override, or disable `heiko-agents-file`,
  `heiko-pr-draft`, and `heiko-agents-policy` through the standard ADR 0066
  plugins repository workflow.
- Daily token caps and PR draft generation remain fail-closed if a user's
  override is disabled or fails its tests.
- `heiko-ui` and `heiko-agents-host` lose ~600+ lines of hardcoded policy
  without introducing any Rust fallback duplication.
- Follow-up ADR 0071 remains free to migrate `heiko-agents` UI/tools once the
  required Luau UI extension points and agent-scoped secret inputs are designed.
