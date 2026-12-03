# heiko-memory

A zettelkasten for heiko's runs (`docs/reference/plugins.md`, `heiko-memory`):
one idea per Markdown note, with TOML front matter, linked and typed, in
`heiko-memory/` in heiko's folder for each repository, and in heiko's data
folder for the person's notes across projects. A project's notes are
those of all its repositories and the person's: a run searches them all
and writes a new note to its home repository, and the project's page
lists them together. It also imports what
Claude Code and Codex learned on this computer (ADR 0044), as proposals
the person keeps or drops.

It was the Rust crates `heiko-memory` and `heiko-memory-host` until
2026-11-10 (ADR 0050, gap L).

- `src/plugin.luau`: the five tools (`memory_write`, `memory_search`,
  `memory_read`, `memory_link`, `memory_attempt`), what a run starts with, the request
  before compaction drops a conversation, the pass after a run, stale
  marks from each turn's commit, its pages, `app`, setup step, settings,
  the import job and the actions its pages carry out.
- `src/memory.luau`: one scope's notes and their index; every write is
  checked, redacted and indexed here. The scopes of a hook: its
  project's repositories', the home first, and the person's.
- `src/note.luau`: a note and its file (with host `toml` front matter).
- `src/store.luau`: the files, with every replaced version kept.
- `src/bm25.luau` and `src/recall.luau`: search, and one hop along links.
- `src/safety.luau`: secrets redacted, instructions refused.
- `src/render.luau`: what the model reads, and the rules the memory
  requests keep notes by (`WORTH`, ADR 0062).
- `src/text.luau`: words and white space via host `unicode` and `heiko.text`.
- `src/import_read.luau` and `src/import.luau`: what Claude Code and
  Codex kept, read, and the proposals, checkpoint and job of an import.
- `src/ui_notes.luau`, `src/ui_import.luau` and `src/ui_settings.luau`:
  the notes pages, the review page, banner, menu entry and setup step,
  and the settings pane.
- `src/drawn.luau`: what the tests draw; only tests use it.
- `tests/demo.luau`: the fixture `demo`, what heiko's demo shows of
  memory, made by the plugin's own functions.
- `tests/inbox.luau`: the inbox item's lifecycle, as a state machine on
  fake files, and its detail on the desktop and a phone.

The notes an import has ready for one of a project's repositories are
an item in the project's inbox (ADR 0075; `ui_import.inbox`), under the
repository's name: Keep N notes (`import_keep`) keeps the ticked ones
and leaves the rest to the review page, Not now leaves them all there,
and Review opens that page. The sidebar's row counts the notes and
carries no mark.

`heiko-plugin test plugins/heiko-memory` runs its tests; `--bless` writes
its fixtures again.
