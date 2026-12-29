# Compaction

[`heiko-compaction`](../../plugins/heiko-compaction/heiko.toml) is the
[standard distribution's](../../plugins/built-in.toml) compaction plugin.
It uses the ordinary Luau [rewrite hook](plugins.md#context-rewrites).
The [hook](../../plugins/heiko-compaction/src/plugin.luau) decides when
to compact. The [rules](../../plugins/heiko-compaction/src/compaction.luau)
select older messages, shorten tool results and construct summary prompts.
The [agent loop](../../crates/heiko-agent/src/context.rs) supplies the
token estimate.

Its settings are `idle` (on), `reserve_tokens` (16,384),
`keep_recent_tokens` (20,000), `window` (0, the model's), `elide_enabled`
(on), and `elide_tool_output_chars` (2,048). Its pane shows the switches
for idle chats and Pass 1 tool-output elision.

## Two-stage compaction

On a soft-threshold trigger (`estimated_tokens > context_window -
reserve_tokens`), `heiko-compaction` runs in two stages:

1. **Pass 1 — Deterministic rule-based elision** (when `elide_enabled` is
   on). Before calling the model, it scans older `toolResult` messages
   strictly outside the `keep_recent_tokens` tail (never touching the
   latest message or an earlier summary):
   - **Deduplicate repeated identical outputs:** earlier identical copies
     of a tool output (such as repeated reads of the same file) are
     replaced in place with a short pointer
     (`[superseded by later read of <path>]` or
     `[superseded by later <tool> output]`).
   - **Elide stale large tool outputs:** remaining tool results longer
     than `elide_tool_output_chars` (default 2,048) characters are
     replaced in place with a compact tombstone (`[elided tool output:
     ...]`) preserving the tool name, call id, file path (if any),
     original byte and line counts, and a short head+tail snippet.
   - Estimated tokens are recalculated by subtracting the saved tokens.
     If Pass 1 brings estimated tokens back below threshold, the in-place
     rewrite (`drops_conversation = false`) is applied with elision
     metadata (`stage = "elision"`, `elided_count`, `deduplicated_count`,
     `tokens_saved`, `chars_saved`) and **Pass 2 LLM summarization is
     skipped**.
2. **Pass 2 — LLM summarization.** If Pass 1 is disabled, finds nothing
   to elide, or still leaves estimated tokens above threshold — or on a
   hard `overflow` or `idle` trigger — compaction falls through to LLM
   summarization as described below.

## When it triggers

- **Threshold.** The loop checks before the first request of a resumed
  session and after a turn that leads to another request. The plugin
  acts when estimated tokens exceed `max(window - reserve_tokens, 0)`
  and its retry delay has elapsed. A positive `window` setting overrides
  the model's window. Without either, the threshold check is skipped.
- **Overflow.** With the context mirror enabled, the
  [loop](../../crates/heiko-agent/src/runner.rs) can first remove the
  last complete tool exchange from the working view and retry once.
  If that repair is unavailable or the retry still overflows, the loop
  offers the transcript to rewrite plugins. A successful rewrite gets
  one further retry under the original deadline. An unresolved overflow
  ends the run.
- **Failures.** A failed summary leaves the working context unchanged.
  At the threshold, the plugin logs the failure and waits 2, 4, 8, 16
  and then 32 turns between attempts. Overflow and idle requests bypass
  this delay.

## Editing the working context

The [context mirror](../../crates/heiko-agent/src/context_mirror.rs)
gives a session a readable view of its working transcript. Editing the
Markdown file has no effect. Use the [context tool](../../crates/heiko-agent/src/context_mirror/tool.rs)
in Codemode to request an edit.

```luau
local page = tools.context({ op = "read" })
return tools.context({
    op = "note",
    revision = page.revision,
    text = "The failure only appears after a restart. Check the saved state next.",
})
```

Use `revision` within the same batch or `next_revision` on the next turn.
Read again if the revision is stale. The [edit operations](../../crates/heiko-agent/src/context_mirror/edit.rs)
address whole exchanges by their displayed IDs.

| Operation   | Effect                                                         |
| ----------- | -------------------------------------------------------------- |
| `note`      | Adds `text` as a working note.                                 |
| `prune`     | Removes `ids` in displayed order.                              |
| `summarize` | Replaces consecutive `ids` with `text` supplied by the caller. |
| `rewind`    | Keeps exchanges through `after` and adds `text`.               |

The loop accepts one edit per tool batch and applies it after storing
the batch. The current request is protected. File changes and other tool
effects remain in place. See [Working context](../../plugins/heiko-skills/skills/context-management/SKILL.md)
for paging, archived messages and read-only inference traces.

## Idle compaction

The [desktop host](../../crates/heiko-ui/src/host/idle.rs) can summarize
a finished chat before its prompt cache expires. By default, it requires
at least half the model's context window, schedules the attempt 90% of
the way to expiry and skips attempts more than 60 seconds late.
A new message can interrupt the attempt. **Compact idle chats** controls
whether the plugin accepts idle requests.

Only plugins that opt into `start_idle` participate. The ordinary
`start` hooks do not run. The plugin uses the last request's settings
and asks in the chat's own conversation, sending the prefix up to the cut
followed by the summary instructions. That request can reuse the cached
prefix and covers a split turn in one pass. The rewrite carries the
`idle` trigger and leaves the session finished. See the
[host tests](../../crates/heiko-host-app/tests/compaction.rs).

## Token estimate

1. Start from the context size the last successful assistant message
   reports: its `total_tokens`, or, when that is zero, input, output
   and cached tokens together (pi's `calculateContextTokens`).
2. Add `chars / 4`, rounded up, for every message after it.
3. Images count as 4,800 characters.

If no assistant message has reported usage yet, every message is
estimated with `chars / 4`.

## Cut point

1. Walk backwards from the newest message, adding up estimated tokens,
   until `keep_recent_tokens` (default 20,000) is reached.
2. Snap to a valid cut point: never between a tool call and its result,
   and never on a tool result.
   Snapping moves the cut to the next valid point, so an oversized
   tool result can leave less than `keep_recent_tokens` after the cut
   (and a trailing one, with no valid point after it, pulls the cut
   back to the last valid point instead: pi #9740).
3. Outside idle compaction, if the cut falls inside a single oversized
   turn, summarize its prefix separately and merge the two summaries.

## Summary request

- **Model.** Outside idle compaction, `heiko.infer` makes a separate
  request with the plugin's instructions and the effort recorded at
  session start. The [plugin model settings](../decisions/0091-agent-workspaces.md)
  apply. A split turn can require a second request.
- **Input.** The messages being dropped are serialized into a single user
  message inside `<conversation>…</conversation>`. Each tool result is
  cut to its first 2,000 characters, followed by
  `[... N more characters truncated]`.
- **Prior summary.** When the first message matches the plugin's saved
  summary, the request uses the update prompt and includes that summary.
- **Output limit.** None is sent. The ChatGPT plan route rejects
  `max_output_tokens` ([0011](../decisions/0011-sign-in-with-chatgpt.md)),
  so the summary is as long as the model makes it. A summary cut off by
  the model's own limit stops with `length` and is rejected (below).
- **Retries.** The request goes through the run's retry policy, so a
  dropped connection is retried like any other turn.
- **Rejected summaries.** Compaction fails, and writes nothing, when the
  response (`infer` refuses it, and says why in `reason`):
  - stops with `error`: `Summarization failed: <message>`;
  - stops with `length`, because a cut-off summary must not become a
    checkpoint:
    `Summarization failed: generation hit the token cap and the summary is incomplete`;
  - contains a tool call: `Summarization attempted to call a tool`.
- **Structure.** The main summary prompt requests these headings.

```
## Goal
## Constraints
## Progress
### Done
### In Progress
### Blocked
## Key Decisions
## Next Steps
## Critical Context
```

- **File lists.** Lists of files read and modified are appended. They are
  taken from the `path` argument of `read`, `write` and `edit` calls and
  carried forward between compactions.

## What the prompts add

The prompts are pi's, format and all, with three rules of heiko's, in
its own words, after the compactor prompt of OptChat
(<https://gist.github.com/VictorTaelin/91837951a5ce5b38f341ec1ba1df6449>,
section 5), which was tuned over many iterations for summaries that
stand in for a conversation:

- **The user's words first.** Before its format, every prompt ranks
  what to keep: the user's own words (requests, decisions, corrections,
  preferences and their reasons, near verbatim), then anything with
  lasting effect and what failed, then findings and the assistant's
  replies, and tool calls last. A correction given in chat then
  outlives the tool output around it.
- **Tool output is described, not copied.** "Read X: it holds the type
  checker's main loop" serves a later turn better than the first lines
  of X.
- **Progress only as far as it went.** pi's format has Done and In
  Progress lists; the prompt asks that a task go under Done only when
  the conversation shows it finished, since a summarizer tends to
  inflate progress.
- **Material, not a request.** The system prompt says not to reply to
  the conversation, carry out what it asks or add to it, tool results
  included, which also keeps an injected command in a tool result from
  steering the summary.

heiko-memory's flush and consolidation prompts carry the same rules for
the notes they write. Thinking stays in the serialized conversation:
OptChat leaves it out because one vendor's reasoning safeguard refused
its compactor on it, which does not apply to the models heiko uses.

## After compaction

- The [loop](../../crates/heiko-agent/src/runner/seams.rs) stores one
  atomic [context edit](../../crates/heiko-store/src/lib.rs) for each
  rewrite. It references retained messages by position and includes the
  new or changed messages, trigger, token estimates and plugin details.
  Native sessions archive removed rows in their own artifact store,
  including during idle compaction. The model can use the archive handle
  to read the original messages.
- The host inserts the summary as a generated user message. Its archive
  receipt occupies a separate row with source `context_archive`. On
  resume, the plugin matches the opening generated message to the saved
  summary. It skips the receipt, updates that summary and carries forward
  its file lists. A person pasting the same text cannot set either source.
- The loop emits `ContextRewritten` for the rewrite.
- The next turn sends a full request, because the transcript changed. The
  WebSocket continuation chain restarts from there.
