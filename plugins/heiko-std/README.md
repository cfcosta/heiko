# heiko-std

The standard part of `heiko`: what `require("heiko")` gives every plugin
beyond declaring itself and drawing (ADR 0058). It is not a plugin heiko
runs. Its files are read from heiko's packages folder, as the plugins'
are, and installed into the `heiko` module of every plugin's VM.

| File                  | Gives                                                                                                                                                                                                                          |
| --------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `src/text.luau`       | `heiko.text`: `is_space`, `trim`, `trim_start`, `trim_end`, `blank`, `one_line`, `first_line`, `lines`, `starts_with`, `ends_with`, `prefix`, `tail`, `cut`, `cut_bytes`, `clip`, `codes`, `escape_rich`, `strip_ansi`, `list` |
| `src/count.luau`      | `heiko.count`: `plural`, `tokens`                                                                                                                                                                                              |
| `src/values.luau`     | `heiko.values`: `count`, `copy`, `shallow_copy`, `copy_list`, `same`, `same_entries`, `is_array`, `contains`, `opt`, `strip_nulls`, `sorted_keys`                                                                              |
| `src/store.luau`      | `heiko.store`: `get`, `get_many`, `list`, `search`, `put`, `delete`, `commit`, `transact` (`tx.bump`), `bump`, `app`, `of(owner)`, `owners`                                                                                    |
| `src/search.luau`     | `heiko.search`: `upsert`, `delete`, `clear`, `reindex`, `query`, `query_at`, `namespace`, `app`, `of(owner)`                                                                                                                   |
| `src/files.luau`      | `heiko.files`: `read`, `list`, `image`, `frontmatter`, `roots`, `remote`, `repositories`, `repository`, `write`, `remove`, `rename`, `mkdir`, `normalize_remote`                                                               |
| `src/http.luau`       | `heiko.http`: `request`                                                                                                                                                                                                        |
| `src/github.luau`     | `heiko.github`: `rest`, `pages`, `graphql`, `graphql_pages`, `download_log`, `issues.*`, `pulls.*`, `actions.*`, `repos.*`, `search.*`, pure helpers, `fake`                                                                   |
| `src/decide.luau`     | `heiko.decide`: `valid_p`, `ask`, `scores`, `scores_all`                                                                                                                                                                       |
| `src/infer.luau`      | `heiko.infer`, `heiko.infer_all`, `heiko.find_model`                                                                                                                                                                           |
| `src/clock.luau`      | `heiko.now`, `heiko.now_ms`, `heiko.time`: `SOONEST`, `FURTHEST`, `format`, `parse`, `duration`, `parse_duration`, `valid_wake_name`, `check_horizon`                                                                          |
| `src/compaction.luau` | `heiko.compaction`: `window_of`, `overfull`, `backoff_turn`, `cut_tail`, `format_call_args`, `format_call_json`, `transcript`                                                                                                  |
| `src/tests.luau`      | `heiko.tests`: `summary` (the test harness is `heiko.test`)                                                                                                                                                                    |

Each file returns a function that takes `heiko` and adds its part.
`src/plugin.luau` is an empty plugin, there so the tests have a store,
files, HTTP, the decider and the model to reach.

A function belongs here when several plugins wrote it by hand and it
has one right answer. It keeps its name and its meaning once here.

## Tests

`heiko-plugin test plugins/heiko-std` runs `tests/`: cases and properties
for every function, the ones that await called as a hook calls them
(`run:call`). The host checks `heiko.text.is_space` against Rust's own on
every code point (`crates/plugins/heiko-luau-plugins-host/tests/std.rs`).

heiko reads the files once, as it starts.
