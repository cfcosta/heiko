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

## Workspace context

A named agent can keep up to 4096 UTF-8 bytes of durable facts in
`memory/context.md`. New sessions read this file. Resumed sessions
receive the revised text only when it changes, or a single notice when
it is cleared. A read failure leaves the last delivered version in place
until the next successful read. The agent's Memory page shows it above
the chronological log and filters it with the same search field. The file
stays out of the log and search index.

Call `memory_context({})` to read the current text. To replace it, pass
`previous` with the text you read and `text` with the full replacement.
An empty replacement clears the file. Heiko checks the saved text again
before replacing the file. If it changed, read it again and reconcile
your edit. If the display hides a secret or unsafe text, remove that
content in the local file first. The personal workspace and shared notes
have no access to this file.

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
