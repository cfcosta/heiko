# Dashboards

A good dashboard answers one question at a glance: what matters now? It opens with that in words, puts what waits for the person first, and names finished work. Leave out counters that are zero and numbers nobody acts on. The `company` example is heiko’s own first page: read its `home.luau` before you write one.

## Pieces

- **A page about work:** `ui.title(text, { subtitle?, face? })` is the one large line a page opens with: say there what matters most now. `ui.item(title, { face?, detail?, note?, card?, record?, children? })` is one thing on a line, with its buttons in `children`; `card = true` is for what waits for the person. `ui.tile(label, text, action, args, { faces?, notes? })` is a choice as large as a card (up to 3 faces and 4 notes). `ui.lanes({ from, to, ticks?, rows, share? })` shows who did what when: 1–24 rows of `{ title, face?, detail?, spans, share? }`, up to 48 spans of `{ from, to, label?, tone? }` a row and 12 ticks, all inside `from` and `to`. `ui.chart("columns", …)` has upright bars, such as the days of a week. A face is `{ agent = name }`, `{ app = title }`, `{ icon = name }` or `{ number = n }`.
- **Beside the body:** a page can have an `aside` next to its `body`, for what is read second. A narrow window shows it under the body.
- **Links:** `ui.open(label, to, kind?)` leads to `"repositories"`, `"phones"`, `"plugins"`, `"models"`, `"issues"`, `"active_work"`, `{ agent = name }`, `{ app = id }` or `{ session = id }`. A link changes nothing and has no `app_press` ordinal.

## What it can read

- **Who worked when:** `ctx.work` has `now`, the `sessions` of the last day (`{ id, agent, title, tokens, last, last_time, spans }`, latest first, each span a `{ from, to }` of work), the tokens of the last seven `days` (`{ day, date, tokens }`), and the whole `hours` of the last day (`{ at, time }`) to label a chart with. Times are Unix seconds, and `time` texts are in the person’s time zone. `ctx.apps` lists the other apps as `{ id, title }`. `ctx.connected` says what the person connected: `repositories`, `phones` and `tools` as counts, and `github` as the account name or `""`.
- Put a slice in `reads` only when the page shows it. Each change in a slice draws the page again.
