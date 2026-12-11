# heiko-memory

SQLite-backed hierarchical chronological memory (OptMem) for heiko's runs
(`docs/reference/plugins.md`, `heiko-memory`).

Every project keeps an append-only chronological log (`log:<id>`) and a
power-of-two binary summary tree (`tree:<size>:<k>`) in its own SQLite
plugin store (`heiko.store`), while lasting cross-project user preferences
and external agent import state live in the app-level SQLite store
(`heiko.store.app`). No text, Markdown, or JSON memory files are written
to disk.

- `src/plugin.luau`: the four tools (`memory_note`, `memory_zoom`,
  `memory_recall`, `memory_forget`), zero-turn `start` wake injection with
  follow-up prompt-cache deduplication, sub-agent read-only gating,
  pre-compaction (`rewritten`) and post-run (`run_end`) distillation,
  VCS commit and edit staleness marks, background parallel tree compression
  (`jobs.memory`), external agent imports (`jobs.import`), and UI pages.
- `src/tree.luau`: pure OptMem block math (`ENTRY_BYTES = 280`,
  `RAW_MAX = 16`, `cover`, non-blocking `resolved_cover`, `pending`,
  `pending_level`, and padded SQLite B-tree keys).
- `src/memory.luau`: SQLite `Scope` operations (`note`, `wake`, `zoom`,
  `recall` over SQLite FTS5 BM25 and streaming regex, `forget`,
  `mark_stale`, and parallel `nap_batch` via `heiko.infer_all`).
- `src/render.luau`: Turn-1 `<memory>` wake context, 280-byte scale
  reference (`SCALE_280`), compression and distillation prompts (`WORTH`),
  and tool replies.
- `src/safety.luau`: secret redaction and prompt-injection refusal.
- `src/import_read.luau`, `src/import.luau`, and `src/bm25.luau`: read-only
  scanning of Claude Code, Codex, and Antigravity folders and SQLite-backed
  import checkpoints, chunk buffers, and held entries.
- `src/ui_notes.luau`, `src/ui_import.luau`, and `src/ui_settings.luau`:
  the two-tab Memory page (`Wake view` and `All memories`), summary block
  inspection with `Rebuild summary`, external import setup/banners, and
  settings (`wake_lines`, `after_each_run`, writer model/reasoning).

`heiko-plugin test plugins/heiko-memory` runs its unit, property, and loop
tests; `--bless` updates its fixtures.
