---
name: context-management
description: "Load on long, multi-phase, or high-context runs before editing `.heiko/context.md`, reading offloaded `art:<id>` handles, or inspecting sub-agent crew mirrors. Teaches the 3-zone layout (frozen prefix, working ledger, rolling tail) to keep context lean while preserving prompt-cache reuse."
---

# Context Management (3-Zone Layout)

Your live working transcript is mirrored at `.heiko/context.md`. You can inspect, prune, or condense it with standard file tools. System instructions stay outside the mirror and remain immutable. Every edit is validated on turn end; malformed delimiters or unpaired tool calls roll back automatically, and the last tool result of that turn then says `[context edit rejected: ...]`. Read the file again before you retry.

You may make up turn kinds that suit the work, such as `[[CTX_TURN search]]`: they are kept as notes under that name.

Organize the transcript into three zones so you stay sharp without thrashing the prompt cache.

## Zone A — Frozen Prefix

Zone A holds the opening turns: system instructions (outside the mirror), Turn-1 memory wake, and the initial task or input handle.

- **Do not edit Zone A.** Changing or deleting an early turn invalidates every cached token after it.
- Keep the initial task statement and opening handles intact so every subsequent turn hits the prefix cache.

## Zone B — Working Ledger (`role=notes`)

Zone B is a compact working ledger / scoreboard kept near the top, immediately after Zone A.

- Track: active goal, phase checklist, verified facts, key paths, open questions, and relevant `art:<id>` handles.
- **Update Zone B only at phase boundaries** (for example, when moving from investigation to implementation, or from implementation to verification). Editing Zone B every turn forces a cache re-prefill of Zone C on every turn.

## Zone C — Rolling Tail

Zone C holds recent exploration turns, tool calls, and raw tool outputs.

- **Prune and condense in batches**, not on every turn. Let several turns accumulate, then summarize completed exploration or drop noisy tool outputs in one edit.
- **Prefer tail edits over early edits.** Watch the `[meter: ...]` line on the last tool result of each turn:
  - `cached K%` shows prompt-cache reuse.
  - `re-prefill +Xk` appears when an edit invalidated previously cached prefix tokens — use it to judge the cache cost of early vs. tail edits.
- Never orphan a tool call or tool result: when removing a tool turn, remove both the `[[CTX_TOOL_CALL ...]]` and its matching `role=toolResult` turn together.

## Zero-Loss Archival and `art:<id>` Handles

Oversized inputs, large tool outputs, and any turns you drop or condense from `.heiko/context.md` are archived into immutable artifact handles (`art:<id>`).

- Condense confidently: raw pre-edit turns are snapshotted automatically when artifact storage is active, and a `[Context edited: ...]` notice in the transcript carries the `art:<id>` handle that holds them. Keep the handles you may need when you prune those notices.
- When you need exact lines from an externalized or archived payload, read a bounded slice on demand via `artifacts.read_range("art:<id>", offset, limit)` or `artifact_read` instead of pasting large blobs back into the transcript.

## Crew Context Mirrors (`.heiko/crew/<id>/context.md`)

When you spawn sub-agents, each sub-agent mirrors its live working transcript read-only into `.heiko/crew/<id>/context.md` inside your workspace.

- Read `.heiko/crew/<id>/context.md` to check a sub-agent's live progress, inspect exact findings, or diagnose a stall without asking it to repeat work.
- Treat `.heiko/crew/<id>/context.md` as read-only: edits there do not modify the sub-agent's own transcript.
