# heiko-memory

Heiko keeps a chronological log for each named agent and another for
the personal workspace. Ending a chat or changing checkouts leaves that
log in place. Shared user preferences have a separate app-wide log.

- `memory_note` appends to the current workspace by default. Use
  `scope = "user"` only for preferences that should apply everywhere.
  With a checkout open, `files` can list paths relative to that
  repository. Heiko tracks them by repository ID and path so a rename
  keeps the link and another repository can use the same path safely.
- `memory_recall` searches both logs unless the caller selects one.
  Keyword queries use Tantivy and regex queries scan the SQLite log.
- `memory_zoom` opens a note or expands one level of a summary. The
  `user:` prefix selects a shared entry.
- `memory_forget` drops a summary and its ancestors so the background
  job can rebuild them. The raw entries remain available.

## How notes reach the next run

`src/plugin.luau` supplies the first turn with a compact view of each
log and sends further updates as changes arrive. Each log has its own
cursor. If the prompt omitted notes, their summary reaches the session
once the full history fits. A successful file edit marks linked notes
as stale. Correcting a note or marking it stale invalidates affected
summaries so the next pass can rebuild them. Heiko can also collect
findings during compaction and after a run. The settings pane controls `wake_lines` and
`after_each_run`.

`src/memory.luau` stores `log:<id>` entries and `tree:<size>:<k>`
summaries. The `memory` job compresses adjacent blocks in parallel.
`src/tree.luau` picks a cover of recent notes and older summaries,
using smaller blocks while a summary is pending. The Memory page
lets you inspect the underlying entries and request a rebuild.

Run `heiko-plugin test plugins/heiko-memory` to check the tools,
storage, compression and run hooks.
