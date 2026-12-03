# heiko-std

The standard part of `heiko`: what `require("heiko")` gives every plugin
beyond declaring itself and drawing (ADR 0058). It is not a plugin heiko
runs. Its files are read from heiko's packages folder, as the plugins'
are, and installed into the `heiko` module of every plugin's VM.

| File              | Gives                                                                                                                                                                                                                  |
| ----------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `src/text.luau`   | `heiko.text`: `is_space`, `trim`, `trim_start`, `trim_end`, `blank`, `one_line`, `first_line`, `lines`, `starts_with`, `ends_with`, `prefix`, `tail`, `cut`, `cut_bytes`, `clip`, `codes`, `escape_rich`, `strip_ansi` |
| `src/count.luau`  | `heiko.count`: `plural`, `tokens`                                                                                                                                                                                      |
| `src/values.luau` | `heiko.values`: `count`, `copy`, `shallow_copy`, `copy_list`, `same`, `is_array`, `contains`, `opt`, `strip_nulls`, `sorted_keys`                                                                                      |
| `src/store.luau`  | `heiko.store`: `get`, `list`, `put`, `delete`, `commit`, `transact`, `bump`, `of(project)`                                                                                                                             |
| `src/files.luau`  | `heiko.files`: `read`, `list`, `image`, `frontmatter`, `roots`, `remote`, `repositories`, `repository`, `write`, `remove`, `rename`, `mkdir`                                                                           |
| `src/http.luau`   | `heiko.http`: `request`                                                                                                                                                                                                |
| `src/decide.luau` | `heiko.decide`: `ask`, `scores`, `scores_all`                                                                                                                                                                          |
| `src/infer.luau`  | `heiko.infer`, `heiko.infer_all`                                                                                                                                                                                       |
| `src/clock.luau`  | `heiko.now`, `heiko.now_ms`, `heiko.time`: `format`, `parse`, `duration`                                                                                                                                               |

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
