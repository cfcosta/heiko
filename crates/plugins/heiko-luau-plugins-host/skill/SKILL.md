---
name: heiko-plugins
description: Writing, changing and testing heiko's Luau plugins, in the heiko-plugins repository. Load it before you write or change a plugin, or when someone asks heiko to do something on its own whenever a run calls a tool, stops, or ends a turn.
---

# heiko's Luau plugins

A plugin changes how heiko's runs go: it adds tools the model can call,
looks at each tool call before it runs (to block it or flag it for
review), checks a run before it stops, and shows a line in the run's
status. Plugins are Luau files in the `heiko-plugins` repository, one
folder each:

```
<name>/
  heiko.toml           -- what it is: name, version, description
  src/plugin.luau    -- returns the plugin: heiko.plugin { ... }
  src/<module>.luau  -- modules of its own: require("<module>")
  tests/<file>.luau  -- its tests, run against fake runs
  README.md        -- what it is for, for the person
```

`heiko.toml` has `name`, the folder's; `version`, three numbers such as
`0.1.0`; `description`, one line for the Plugins screen; and `entry`, if
the plugin starts anywhere but `src/plugin.luau`. Nothing else goes in
it. The name and the description live only there: `heiko.plugin { ... }`
refuses them. A plugin is active once its
commit is on `main` and its tests pass. Write it, write its tests, run
`plugin_test` with the plugin's name until they pass, then commit. When
your turn ends, heiko lands your commits on `main` by itself if every
plugin you changed passes and reaches nothing new; this chat goes on.

## What the person sees

When `main` moves, heiko loads every plugin, runs its tests and shows the
outcome on the Plugins screen:

- **Active**: its tests pass, and it reaches nothing it did not before.
- **Waiting**: it reaches further than the version the person allowed:
  a new tool in `uses`, `decide` or `infer`, or a new `before_tool` or
  `before_stop`. The person clicks Allow; until then, the version
  before stays active. Say so when you commit such a change.
- **Failing**: its tests fail; the version before stays active.
- **Broken**: it does not load; the error and its line show.

A change is live at once, with no new chat or message:

- **In this chat**, a plugin as this workspace has it runs from your
  next model request, once `plugin_test` would pass and it reaches
  nothing new. Write it, test it, then use it right here.
- **Everywhere else**, once it lands on `main`: heiko lands this chat's
  commits when a turn ends with every plugin you changed passing and
  reaching nothing new, and this chat goes on from there. Work that
  fails its tests, waits for the person, or would conflict stays here
  until a later turn fixes it; say so to the person.
- A tool the run did not start with is not in your tool list: call it
  from `codemode`, where `search_tools` finds it. From the next message
  it is a tool like the others. A changed tool you already have runs
  its new version.

## The plugin

```luau
local heiko = require("heiko")
local ui = heiko.ui

return heiko.plugin {
  uses = { tools = { "exec_command" }, decide = false, infer = false,
           network = { "ntfy.sh" }, secrets = { "ntfy" },
           transcript = false, archive = false, chats = false,
           files = { "workspace" } },
  settings = { schema = { ... }, default = { ... }, view = function(settings, model, env) end },
  tools = { name = { description, parameters, kind, subject, call, step } },
  start = function(plan, model, env) end,
  before_tool = function(call, model, env) end,
  before_request = function(request, model, env) end,
  after_tool_result = function(result, model, env) end,
  rewrite_context = function(view, model, env) end,
  rewritten = function(info, model, env) end,
  before_stop = function(stop, model, env) end,
  turn_end = function(turn, model, env) end,
  continues = 10,            -- times before_stop may keep a run going
  events = { "tool_end" },   -- what `on_event` hears
  on_event = function(event, model, env) end,
  run_end = function(run, model, env) end,
  view = function(model, env) end,
  actions = { name = function(args, model, env) end },
  nav = { label = "Deploys", icon = "plug", page = "deploys" },  -- its sidebar entry
  pages = { board = function(params, model, env) end },  -- its pages, of a project or of the app
  project_nav = { label = "Todo", page = "board", icon = "list" },  -- its entry under each project
  project_menu = { label = "Todo", page = "board", icon = "list" },  -- in each project's menu
  keys = { ["alt-g"] = "board" },  -- any non-reserved shortcut, to a page of the project
  accent = "teal",                 -- optional theme accent: orange, teal, yellow, cyan, blue, sky, purple, green (also allowed in heiko.toml)
  drafts = { "search" },           -- inputs its pages read as typed: params.drafts
  project_data = function(_, model, env) end,   -- what its entry under a project shows
  recover = function(input, model, env) end,  -- as heiko starts: the runs cut off
  run_started = function(input, model, env) end,  -- a run of the project started: return its issue's id
  run_landed = function(input, model, env) end,   -- a run of the project landed
  commands = { name = { description, args, icon, popover, run = function(text, model, env) end } },
  jobs = { name = { every = 3600, label = "...", run = function(_, model, env) end } },
  fills = { "heiko.title" },  -- the slots it fills
  title = function(run, model, env) end,
  notify = function(notice, model, env) end,
  compaction = { rewriters = { "heiko-fast-compaction" } },
}
```

Every field is optional. `tools` adds tools the model can
call, each with its arguments' JSON Schema, its `call` and, to say
what a call did on its line, its `step`; `subject` names the argument a
call is about, shown while it runs, and `kind` (look, search, change,
run, reach or people) colors its name. A tool with `when = "on"` is offered only while the
boolean setting `on` is on. One with `model_only = true` is the model's
alone, never a script's: a tool whose call waits for the person
(`heiko.cmd.ask`) should be, as a script's call ends with the script. One
with `nested = true` is callable only from scripts (`codemode`) and other
tools, never declared directly to the model. In a
tool's `call`, `env.run.call` is the call's id.

### Hooks

Every hook is a function of `(input, model, env)`:

- `input` is what the hook is given, as the table below says, and `nil`
  for a hook that is given nothing (a job's `run`, `project_data`, `app`).
- `model` is the plugin's model for this run (a job's is its own): the
  model itself, not a copy. Change it in place. Never put a new table in its place
  (`model = {}` changes nothing); to reset it, clear its keys.
- `env` is what the run gives the hook: `run`, `now`, `settings`,
  `models` and, in a command, `drafts` (below).

A tool's `call` is `(args, model, env)`, and an action's too. Drawing is
different: `view` is `(model, env)`, a tool's `step` is `(input, model,
env)` with `input = { call, result }`, and `settings.view` is
`(settings, model, env)`. Each draws from a frozen copy of the model,
and none of them may await.

A tool's `step` runs once, when its call ends (for a call that asked
with `heiko.cmd.ask` or `heiko.cmd.allow`, once the person answered, reading
what the action answered), and heiko keeps it with
the result and draws the line (ADR 0064): the tool's name, the
`subject`, the `receipt` and, folded under it, the `body`. The receipt
is a list of `ui.receipt.count(n, noun)` (`noun` in the singular),
`ui.receipt.diff(added, removed, new)`, `ui.receipt.stamp(text, of)`
and `ui.receipt.measure(text)`; the body is one of `ui.form.code(lang,
text)`, `ui.form.matches(lines)`, `ui.form.diff(text, path)`,
`ui.form.names(names, noun)`, `ui.form.output(lines)`,
`ui.form.record({ { key, value } })`, or `ui.form.tree(piece, { folds
})` for one the person works in. heiko cuts a long form short with
`+ N more`. A tool whose step needs more than the model reads returns
`heiko.reply(text, data)`: the model reads `text`, the step `data` as
`input.result`.

| Hook                | Given                                                                                       | Returns                                                                           | Time   |
| ------------------- | ------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------- | ------ |
| tool `call`         | the arguments, as `parameters` describes                                                    | a JSON value, or `error(message)`                                                 | 60 s   |
| tool `step`         | `{ call, result }`: the call's arguments and the result                                     | `{ subject, receipt, body, action }`, kept with the result                        | 200 ms |
| `start`             | `{ input, context, instructions, model, efforts, effort, prefix_tokens }`                   | `nil`, `heiko.start{ context, instructions, effort, input }` or `heiko.fail(why)` | 2 s    |
| `before_tool`       | `{ id, name, args, parent?, nested? }`                                                      | `nil`, `heiko.block(why)` or `heiko.rewrite_args(args)`                           | 2 s    |
| `before_request`    | `{ model, effort, turn, messages, replies }`                                                | `nil`, or `heiko.effort(level)`                                                   | 200 ms |
| `after_tool_result` | `{ id, name, args, ok, text, truncated, details?, structured?, images?, parent?, nested? }` | `nil`, or `heiko.result(text, { flag?, details? })`                               | 2 s    |
| `rewrite_context`   | `{ trigger, turn, tokens, window, messages }`                                               | `nil`, or `heiko.rewrite{ keep, insert, drop_calls, texts, says, body, ... }`     | 10 s   |
| `rewritten`         | `{ plugin, before, after, drops_conversation }`                                             | nothing                                                                           | 2 s    |
| `before_stop`       | `{ text, turn, reason }`                                                                    | `nil`, or `heiko.continue(message)`                                               | 10 s   |
| `turn_end`          | `{ turn, text, calls = { { name, ok } }, cost, tokens, usage, commit? }`                    | nothing                                                                           | 2 s    |
| `on_event`          | `{ kind, turn, ... }`, for each of `events`                                                 | nothing                                                                           | 200 ms |
| `run_end`           | `{ stop, turns, cost, usage, text }`, `text` its last reply                                 | nothing                                                                           | 10 s   |
| `title`             | `{ task, model }`, outside any run                                                          | a title, or `nil`                                                                 | 2 s    |
| `notify`            | `{ title, body }`, outside any run                                                          | nothing                                                                           | 10 s   |
| `view`              | nothing: it reads a frozen copy of the model                                                | `{ status?, note?, page? }`, or `{}`                                              | 200 ms |
| `actions[x]`        | a button's or an input's arguments                                                          | nothing; what it does to `model` stays                                            | 2 s    |

The time is each step's: the hook's own code from its start or an
await to its end or its next await. What it awaits is carried out by
heiko outside that time, with a limit of its own.

- `heiko.block(why)` keeps the call from running; the model reads why.
  `heiko.rewrite_args(args)` replaces the call's arguments before the
  tool runs; the host re-validates them against the tool's JSON Schema
  and rejects invalid rewrites cleanly.
- `heiko.start{ context = { ... }, instructions = "..." }` adds to what
  the run starts with: `context`'s texts open its first message, after
  the ones already there, and `instructions` follow the run's own. The
  plugins after it see what it added. Instructions are sent with every
  request: keep them the same from run to run, or each run pays to
  send them in full. Having `start` at all is new reach. `start` is
  also given the run's `model`, the `efforts` it takes (lowest first),
  its `effort` (`nil` on auto) and
  `prefix_tokens`, what the run inherits and its instructions, which a
  change of effort resends uncached; `heiko.start{ effort = "high" }`
  sets the effort the run starts at, on auto only, the first plugin
  that sets one setting it.
- `heiko.result(text)` has the model read `text` in place of the call's
  result, marked for review; the plugins after it read it as changed.
  `text` is the result's text, cut at 256 KiB (`truncated` says so);
  `images` counts its images, and `nested` is true for a call a tool
  made, such as a script's, whose result goes back to that tool, not
  the model. `heiko.result(text, { flag = false })` does not mark the call
  for review: for a result the plugin cut but kept verbatim, as pruning
  does. With `uses.transcript`, `heiko.await(cmd.transcript())` here is
  what the model had read when it made the call.
  Having `after_tool_result` at all is new reach, which the person
  allows: it changes what the model reads.
- `rewrite_context` is offered the run's context between turns, when a
  request overflowed, and while the run is idle: `messages` holds each
  message's `index` (from 1), `role` (`user`, `assistant`,
  `toolResult`), `text` (whole), `size` (its bytes), `tokens` (the
  loop's estimate of it) and `images`, when it has any, with its
  `parts`, `{ text }` or `{ image = true }` in order; an answer's
  `thinking`, when it has any, and `calls`, each `{ id, name, args,
  order, json }`, `json` the arguments as the model wrote them; a
  result's `call`, `name` and `ok`. `window` is the model's, `nil` when
  it is not known.

  `heiko.rewrite{ keep = { 1, 4 }, insert = { { before = 4, text = "..." } }, drops_conversation = true }` keeps those messages and puts the texts
  before them as the person's; `details`, any JSON, is stored with the
  rewrite. `drop_calls = { "call-1" }` drops those calls with their
  results, and an answer left with neither text nor a call goes too.
  `texts = { { index = 3, text = "..." } }` replaces the text of a
  person's message or a result, its images gone: an answer's text
  cannot be replaced. `heiko.await(cmd.measure(rewrite))` gives `{ before, after }`,
  the bytes of JSON the transcript is and would be after that rewrite,
  to decide whether it saves enough. The last message always stays as it was, and so
  does every call with its results. The first plugin that rewrites
  wins; which plugins may rewrite at all is the person's pick on the
  Plugins screen. Having `rewrite_context` at all is new reach. One
  that errors, when none rewrites, tells the run why: on an overflow,
  the run fails with it. It has ten minutes when it reaches the model
  or the decider, as a compaction's summaries take.

- A plugin may fill seven of heiko's slots, named in `fills`. Filling one
  is new reach, and heiko-luau-plugins must be the slot's pick on the
  Plugins screen; the first active plugin by name that fills it does.
  - `heiko.title`: `title` writes a run's title from its `task` (at most
    36 characters; `nil` leaves the prompt's first line). It runs
    outside any run: `env.run` and `model` are empty.
  - `heiko.notify`: `notify` gets each notice heiko would show while its
    window is not in front. `heiko.give(cmd.notice{ title, body })` shows
    it on the desktop, and a click opens its chat; or the plugin sends
    it where it reaches over HTTP, such as a push service.
  - `heiko.forge`: where repositories are hosted. Its `forge` table
    names the forge (`name`, `id`, the `host` repositories clone from)
    and the secret that signs in (`token`, which `uses.secrets` must
    name); the person sets it on the plugin's settings. heiko clones and
    pushes over HTTPS with it, and never hands it to the plugin. Its
    hooks reach the forge's API over HTTP: `account(input, model, env)` (who
    is signed in), `repos` (a list of
    `{ name, description, branch, pushed_at }`), `can_push` (`{ repo }`, a boolean), `open_pull`
    (`{ repo, title, body, head, base, draft, reviewers }`, answering
    `{ number, url }`) and `checks` (`{ repo, head }`, answering
    `"running"`, `"passed"`, `"failed"` or `"none"`).
  - `heiko.pr-draft`: `pr_draft` composes a pull request draft (`{ head,
    title, body, summary, tests, draft, keep_pushing }`) from `{ repo,
    base, run_id, run_title, slug, prompt, answer, turns, changed,
    commits }`. It runs outside any run and may reach `infer` when
    declared in `uses`.
  - `heiko.agent-policy`: `agent_policy` table (`{ next_due, validate_plan,
    decide_delivery, format_batch, hops_of }`) governs autonomous agent
    scheduling, coalescing windows, daily token caps, event batch
    formatting, and message hop limits (fail-closed if disabled).
  - `heiko.sub-agent-policy`: `sub_agent_policy` table (`{ max_running,
    only_main_spawns, report_end, spawn_description_template, ... }`)
    configures sub-agent concurrency, `spawn` tool wording, and main-chat
    report/forwarding templates.
- `rewritten` hears that a rewrite replaced the context, whoever made
  it: how many messages there were `before` and are `after`.
- `heiko.effort(level)` sends the turn's request with that reasoning
  effort (`"low"`, `"medium"`, `"high"`…), and the ones after it; the
  first plugin that picks one sets it. `messages` counts the transcript.
- `heiko.continue(message)` keeps the run going with `message` as the
  next thing the model reads. A plugin keeps a run going at most three
  times, or as many as it declares, up to 20 (`continues = 10`).
- `heiko.start{ input = text }` gives the model `text` in place of the
  run's message; the first plugin that gives one sets it.
- `heiko.fail(why)`, from `start`, ends the run at once with `why` as its
  error: for a plugin whose own setup is broken, so the run does not go
  on unchecked.
- `turn_end`'s `cost` is what the turn cost, in US dollars. In a run
  with a workspace, `commit = { change, paths }` is the commit the turn
  left: its change id and the paths it changed, however they changed.
- A hook that errors or runs out of time counts as `nil`, and its error
  shows on the Plugins screen. The step that failed keeps nothing it
  changed in the model and drops the commands it gave; the steps before
  it stand. After three failures in a run the plugin
  is off for the rest of it. Never rely on an error to block.
- A tool's `call` refuses with `error(message, 0)`: the model reads
  the message as the call's failure, and it does not count as a
  failure of the plugin's.
- `on_event` hears the run's events that `events` names, each with its
  `kind` and `turn`: `run_start` (`run`, `agent`, `parent?`, `call?`);
  `run_end` (`run`, `stop`, `cost`, `parent?`); `turn_start` (`run`);
  `turn_end` (`run`, `usage`); `tool_start` (`id`, `name`, `args`,
  `parent?`); `tool_end` (`id`, `name`, `ok`, `parent?`); `retry`
  (`attempt`, `delay_ms`, `error`); `steered` (`text`); `continued`
  (`plugin`, `message`); `context_rewritten` (`plugin`, `tokens_before`,
  `tokens_after`, `trigger`); `plugin_charged` (`plugin`, `usage`);
  `plugin_error` (`plugin`, `message`). `usage` carries `{ input,
  output, cache_read, cache_write, reasoning?, total_tokens, cost =
  { input, output, cache_read, cache_write, total } }`. A name not among
  them keeps the plugin from loading.
- Keep what must last in `model`, never in a module's top-level
  values: the model is what heiko stores, and what a restart starts from.
- Hooks have no clock and no randomness: `os.time`, `os.clock`,
  `os.date` and `math.random` are not there. The time is `env.now`.
- A plugin whose `uses` names `infer` or `decide` may await them from every
  run hook but `on_event` (`start`, `before_tool`, `before_request`,
  `after_tool_result`, `rewrite_context`, `rewritten`, `before_stop`,
  `turn_end`, `run_end`), and those hooks then have 60 s, as a tool's
  `call` does. The run waits for them: a model call in `before_request`
  delays every request it runs before, so keep it to the turns that
  need it. A plugin that names neither keeps the times in the table.

### `model`, `env` and commands

A hook reaches nothing itself. Every effect is a **command**, a value
made by `heiko.cmd`, which heiko carries out:

- A command that answers is **awaited**: `heiko.await(command)` gives its
  answer, and `nil` for a value that is not there. The hook stops there
  until heiko has the answer, then goes on.
- A command that needs no answer is **given**: `heiko.give(command)`. It
  is carried out once the hook's step ends, in the order given, so an
  await later in the hook sees what it did.
- A failure raises the command's own message. Catch it with `heiko.try(command)`
  (which returns `true, ...values` or `false, error_message`) or `pcall`
  where the hook goes on without the answer:
  `local ok, text = heiko.try(cmd.files.read("AGENTS.md"))`.
  `heiko.decide.ask`, `heiko.http.request` and `heiko.infer` already return
  failures as values.

```luau
local cmd = heiko.cmd

local notes = heiko.await(cmd.store.get("notes")) or {}   -- a read: awaited
heiko.give(cmd.store.put("seen", env.now.unix))           -- a write: given
local text = heiko.await(cmd.tool("read", { path = "a" })) -- a host tool
heiko.log("read " .. #text .. " bytes")                    -- a line in its log
```

**The rule: across an await, anything may have changed.** Between two
awaits, nothing else touches the model: that stretch of code is one
step. While a hook waits, other things run on the same model: an
action the person pressed, another hook, a job's tick. Another run in
the project may write the store. So after each await, read the model
fields and the store keys you use again. Do not keep a value from
before an await and then decide on it, or write it back. `t.hooks`
(below) finds a hook that does.

```luau
before_stop = function(stop, model)
  local asked = model.goal
  if asked == nil or asked.status ~= "active" then
    return nil
  end
  local answers = heiko.await(cmd.decide.ask({ state = { goal = asked.condition, final_answer = stop.text },
                                          questions = { met = QUESTION } }))
  -- The model as it is now: a Pause may have come while the decider answered.
  local g = model.goal
  if g == nil or g.status ~= "active" or g.condition ~= asked.condition then
    return nil
  end
  ...
end,
```

An action is a message to the same model, not a copy: a Pause pressed
while the check waits is in `model.goal` when the check goes on, and
nothing is lost or done twice.

`heiko.all({ command, ... })` awaits several at once and answers a list,
in order, each `{ ok, values, error }`: `values` is the list of what
that command answered (a JSON null in it stays `json.null`), `error`
why it failed. One that fails does not raise.

`env` holds:

| Field          | What it is                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `env.run`      | `{ id, kind = "main" or "chat" or "sub_agent", project, repos, repo_kind, model, turn }`: `project` is its project's id, `repos` the repositories it works in, `{ id, name, path }` each, its home first; in a tool's `call`, `call` too; in an action, `{ id, project, repos, live, decide }`: whether the run is going on, and a decider key is saved; in a hook of a project outside a run, `{ project, repos }` with all the project's repositories |
| `env.project`  | in every hook that has a project: `{ id, name, repos }`, its id, the name the switcher lists it under, and all its repositories, `{ id, name, path }` each (below)                                                                                                                                                                                                                                                                                      |
| `env.now`      | `{ unix, iso, weekday, local, offset, ms }`; `weekday` is `"Monday"` and so on, `local` the host's time as `YYYY-MM-DD HH:MM`, `offset` its seconds from UTC, `ms` milliseconds since 1970                                                                                                                                                                                                                                                              |
| `env.settings` | what the person set, over `settings.default`; per project when one keeps its own copy                                                                                                                                                                                                                                                                                                                                                                   |
| `env.models`   | the plan's models, newest of each family: `{ id, family, efforts }`                                                                                                                                                                                                                                                                                                                                                                                     |
| `env.drafts`   | in a command's `run`: what its popover's inputs say, by input id                                                                                                                                                                                                                                                                                                                                                                                        |

The commands, in `heiko.cmd`:

| Command                                                                                                                        | What it does                                                                                                                                                                                                                        |
| ------------------------------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `cmd.tool(name, args)`                                                                                                         | in a tool's `call`: one of the tools `uses.tools` names, as `cmd.tool("read", { path = "a" })`; awaited, it gives the tool's answer                                                                                                 |
| `cmd.infer(request)`                                                                                                           | with `uses.infer`: the person's model (below); awaited                                                                                                                                                                              |
| `cmd.decide.ask(request)`                                                                                                      | with `uses.decide`: the decider, in a tool's `call` and every run hook but `on_event`, booked to the run; awaited, it gives `(answers, cost)`                                                                                       |
| `cmd.http.request(request)`                                                                                                    | with `uses.network`: an HTTP request (below); awaited                                                                                                                                                                               |
| `cmd.store.get(key)`, `get_many(keys)`, `list(prefix, opts?)`, `search(prefix, query, opts?)`, `commit(spec)`; `put`, `delete` | with `uses.store`: the plugin's store in the project (below); reads and CAS `commit` awaited, `put`/`delete` given                                                                                                                  |
| `cmd.app_store.*`                                                                                                              | with `uses.store`: the plugin's app-wide store across projects, with the same commands as `cmd.store`                                                                                                                               |
| `cmd.search.upsert(id, fields, opts?)`, `delete(id, opts?)`, `clear(opts?)`, `reindex(docs, opts?)`, `query(text, opts?)`      | with `uses.search`: the plugin's Tantivy BM25 full-text search index in the project; writes are given and committed together at step end, `query` is awaited                                                                        |
| `cmd.app_search.*`                                                                                                             | with `uses.search`: the plugin's app-wide full-text search index across projects, with the same commands as `cmd.search`                                                                                                            |
| `cmd.transcript()`                                                                                                             | with `uses.transcript`, in `before_request`, `after_tool_result` and `rewrite_context`: the run's conversation, whole (below); in `rewritten`, what the rewrite replaced; in `run_end`, the run's conversation as it ended; awaited |
| `cmd.measure(rewrite)`                                                                                                         | in `rewrite_context`: the bytes of JSON before and after `rewrite` (above); awaited                                                                                                                                                 |
| `cmd.archive.path(kind)`; `cmd.archive.write(path, text)`                                                                      | with `uses.archive`: a new file's path in heiko's archive of the run's home repository, awaited; and writing it, once, for its owner alone, given                                                                                   |
| `cmd.files.*`                                                                                                                  | with `uses.files`: `read`, `list`, `image`, `frontmatter`, `roots`, `remote`, `decode_path`, `repositories`, `repository`, `write`, `remove`, `rename`, `mkdir` (below)                                                             |
| `cmd.blobs.put_file(path)`                                                                                                     | with `uses.files`: keeps a file's bytes in the run's project, for `ui.image` (below); awaited                                                                                                                                       |
| `cmd.time.format(at)` (`cmd.time["local"]`), `parse(text)`, `duration(text)`                                                   | the host's local time: formats `at` (Unix seconds) as `YYYY-MM-DD HH:MM`, parses one back, and parses `90m`, `2h` or `3d`; `nil` when invalid; awaited                                                                              |
| `cmd.secrets.has(name)`; `cmd.secrets.forget(name)`                                                                            | whether a secret is set, awaited; emptying it, given (below)                                                                                                                                                                        |
| `cmd.notice{ title, body }`                                                                                                    | in `notify`: a notice on the desktop, whose click opens its chat; given                                                                                                                                                             |
| `cmd.projects()`, `cmd.stores(project)`, `cmd.searches(project)`, `cmd.chats.{wake, start, steer}`                             | with `uses.chats`: the ids of the projects with stores, another project's store or search index (`uses.search`), and waking, starting or steering chats (below)                                                                     |
| `cmd.agents.*`                                                                                                                 | with `uses.agents`: autonomous-agent control (`overview`, `notify`, `asked`, `ask`, `waiting`, `hops_of`, `send`, `schedule`, `scheduled`, `unschedule`, `act`); awaited                                                            |
| `cmd.allow{ title, text? }`                                                                                                    | in a tool's `call`: asks the person Allow/Deny, awaiting `{ allowed, reason }`                                                                                                                                                      |
| `cmd.ask{ questions }`, `cmd.answer{ call, answers?, declined? }`                                                              | in a tool's `call` / UI action: asks a 1..4-question form and delivers the person's response                                                                                                                                        |
| `cmd.interface(action, args)`                                                                                                  | asks the UI to perform a host/own action (`composer`, `send`, `steer`, `start`, `alert`, `copy`, `open`, `reveal`, `setup_done`, `details`, etc.); given                                                                            |

`heiko.log(text)` writes a line on the plugin's page, never for the model.
It needs no `give`.

`heiko.await` works anywhere in a hook's calls: in a module's function
the hook calls too. It does not work in `view`, a `step` or
`settings.view`, nor in a coroutine the plugin makes itself.

`model` is stored with the run: a resumed or forked run keeps it.
JSON has no empty array: use `array({})` for one that must stay a list.

### The model

A plugin with `uses.infer` asks the person's model one task:
`heiko.await(cmd.infer({ task, context, schema?, effort? }))` gives the
answer: its text, or JSON that holds to `schema`. `effort` is `"low"`,
`"medium"` and so on, else the model's own, and a model that does not
take it is asked with its own. `model`, a model or a family, asks that
one in place of `uses.model`'s: a model the person picks in the
plugin's settings. An answer that stopped with an error, was cut off at
the model's output limit or called a tool is refused, and the await
raises why: wrap it in `pcall` where the hook goes on without it.
`heiko.all({ cmd.infer(request) })` keeps the whole answer instead, as
the first of its `values`: `{ ok, value, error, reason }`, `reason`
being `"error"`, `"length"` or `"tool_call"`.

```luau
local ok, summary = pcall(heiko.await, cmd.infer({ task = "Summarize this.", context = text, effort = "low" }))
if not ok then
  heiko.log("no summary: " .. tostring(summary))
  return nil
end
```

With `tools`, the names of the plugin's own tools (no other tool), the
model may call them: each call runs the tool's `call` with the hook's
`model` and `env`, its answer goes back, and the model is asked again,
until it calls none, or none of `wait_for` (every one named, unless
given), or `rounds` (4) are done. `task` goes as written, then
`context` as JSON unless it is `json.null`, with `instructions` if
given; it takes no `schema`. The await gives two values: the last
answer's text, and `calls`, each `{ name, args, ok }` it made; a tool
that raises an error answers the model with it. Changes a tool makes to
`model` stay, as the hook's do.

```luau
local text, calls = heiko.await(cmd.infer({
  task = "Keep what this conversation learned.", context = said,
  instructions = KEEPER, tools = { "note_search", "note_write" },
  wait_for = { "note_search" },     -- a round of only writes ends it
}))
```

With `instructions`, the request is the plugin's own: its instructions
in place of `infer`'s, `task` as the message, as written, then
`context` as JSON unless it is `json.null`, and the answer its text. It
takes no `schema`, and no bound on the message but the VM's. `messages`,
`{ { role = "user" or "assistant", text } }`, go before the task, as a
conversation that sends a reply back; a `task` or a `text` that is a
list of texts is that many blocks.

In `rewrite_context`, `conversation = true` asks in the run's own
conversation: its messages go first, then `task` as written, then
`context` as JSON unless it is `json.null`, on the run's connection with
its instructions, tools and effort. The provider then reads the part the
conversation starts with from its cache, which a request of its own
would send again in full. `conversation = 3` sends only the first three
messages. It takes no `schema`, `effort` or `model`: the run's settings
are what the cache holds.
`uses.model` names a model, or a family (`"luna"`): the plan's newest
of it, else the model the hook would ask without one. In a run, from
any run hook, it asks that model, else the run's, booked to the run. In
a hook outside any run (`title`, `notify`, the forge's) it asks the
model `uses.model` names, or for `title` the run's own when it names
none, booked to the plugin.

### HTTP

A plugin that names hosts in `uses.network` sends requests to them, from
any hook: `heiko.await(cmd.http.request{ method?, url, headers?, body?, timeout? })`
answers `{ status, headers, body, json, truncated }`. A header or the
body names a secret with `"Bearer " .. heiko.secret("ntfy")`: its value
goes in as the request leaves and is taken out of everything that comes
back, so the plugin never sees it. A request may go only to a host
`uses.network` names, and name only a secret `uses.secrets` names; the
person types each secret's value on the plugin's settings pane, kept for
this plugin alone. Redirects are not followed. A new host or secret is
new reach.

A test fakes it with
`spec.http = function(request) return { status, json, body } end`.
A sign-in's token never reaches the
plugin: `keep = { secret = "github", from = "access_token" }` on a
request saves that field of the JSON that comes back as the secret and
takes it out of the answer (`kept` says it did), and `ui.secret(name)`
is an input whose text goes straight to the store.
`heiko.await(cmd.secrets.has(name))` says whether one is set, never its
value, and `heiko.give(cmd.secrets.forget(name))` empties it: signing
out. A test gives `spec.secrets = { github = true }` and reads
`run.secrets`.

### The archive and the transcript

`cmd.archive` keeps what a plugin cuts from the context, whole, for the
model to read back: tell the model the path. It writes only a path
`cmd.archive.path` gave, and never writes one twice. `uses.archive` is
new reach: the plugin writes files on the computer.

A decider request's `state_json`, JSON text, may stand for its `state`:
its keys keep the order the text gives them, which a table cannot
keep.

`heiko.await(cmd.transcript())` is the run's conversation as the model will read it,
each message `{ index, role, text }`: `role` is `"user"`, `"assistant"`
or `"toolResult"`, and `text` is whole. An answer has its `calls`, each
`{ id, name, args, order }`, `order` the names of `args` in the order
the model gave them (a table keeps none); a result has its `call`,
`name` and `ok`. `uses.transcript` is new reach: the plugin reads all
the person said. `before_request` gets `replies`, the agent's messages
so far, to count steps without reading it.

### `heiko`

- `heiko.plugin(table)`, `heiko.block(why)`, `heiko.start(plan)`,
  `heiko.result(text, options)`,
  `heiko.rewrite(rewrite)`, `heiko.effort(level)`,
  `heiko.continue(message)`.
- `heiko.cmd.chats.start`, `heiko.cmd.chats.steer` and `heiko.cmd.allow`:
  typed Elm commands for starting/steering chats and asking human approval.
- `heiko.cmd.agents`: typed Elm commands (`overview`, `notify`, `asked`,
  `ask`, `waiting`, `hops_of`, `send`, `schedule`, `scheduled`, `unschedule`,
  `act`) for autonomous-agent runtime control (`uses.agents`, ADR 0071).
  Plugins may also declare `repo_kinds = { "agent" }` and inspect
  `env.run.repo_kind` (`"agent"` vs `nil`).
- `heiko.cmd.ask` and `heiko.cmd.answer`: typed Elm commands for tool forms
  and action answers.
- `heiko.cmd.interface(action, args)`: typed Elm command asking the UI to
  perform a host/own action.
- `heiko.cmd`, the commands; `heiko.await(command)`, `heiko.try(command)`,
  `heiko.all(commands)`, `heiko.give(command)` and `heiko.log(text)` (above).
- `heiko.secret(name)`: a secret in an HTTP request (above).
- `heiko.text`, `heiko.count`, `heiko.values`, `heiko.store`, `heiko.search`, `heiko.files`,
  `heiko.http`, `heiko.time`, `heiko.decide`, `heiko.compaction`,
  `heiko.infer`, `heiko.infer_all`, `heiko.find_model`, `heiko.now` and
  `heiko.now_ms`: the standard part (below).
- `heiko.machine(spec)`: a lifecycle as data (below).

### The standard part

What most plugins need and should not write again. It is part of
`heiko`, the same for every plugin, and will not change under you.

| Function                                                                                        | What it gives                                                                                                                                                                        |
| ----------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `heiko.text.is_space(code)`                                                                     | whether a code point is white space, as Unicode has it                                                                                                                               |
| `heiko.text.trim(s)`                                                                            | `s` without white space at either end (invalid-UTF-8 safe)                                                                                                                           |
| `heiko.text.trim_start(s)`, `trim_end(s)`                                                       | `s` without leading or trailing Unicode white space                                                                                                                                  |
| `heiko.text.blank(s)`                                                                           | whether `s` is `nil`, `json.null`, empty, or white space alone                                                                                                                       |
| `heiko.text.one_line(s)`                                                                        | `s` on one line: each run of white space one space                                                                                                                                   |
| `heiko.text.first_line(s)`                                                                      | first line of `s` with any trailing `\r` removed                                                                                                                                     |
| `heiko.text.lines(s)`                                                                           | splits `s` into an array of lines (stripping `\r` from `\r\n`, no extra trailing empty line)                                                                                         |
| `heiko.text.starts_with(s, prefix)`                                                             | whether `s` begins with plain `prefix`                                                                                                                                               |
| `heiko.text.ends_with(s, suffix)`                                                               | whether `s` ends with plain `suffix`                                                                                                                                                 |
| `heiko.text.prefix(s, chars)`                                                                   | the first `chars` characters, and whether more is left                                                                                                                               |
| `heiko.text.tail(s, chars)`                                                                     | the last `chars` characters (invalid-UTF-8 safe)                                                                                                                                     |
| `heiko.text.cut(s, chars)`                                                                      | `s` in at most `chars` characters, the last an ellipsis when cut                                                                                                                     |
| `heiko.text.cut_bytes(s, max_bytes)`                                                            | truncates `s` to at most `max_bytes` UTF-8 bytes without splitting a code point; returns `(text, was_cut)`                                                                           |
| `heiko.text.clip(s, head, tail)`                                                                | keeps `head` leading and `tail` trailing characters joined by `" … "` when shortened                                                                                                 |
| `heiko.text.codes(s)`                                                                           | its characters as an array of code points                                                                                                                                            |
| `heiko.text.escape_rich(s)`                                                                     | escapes markdown metacharacters for safe interpolation inside `ui.rich`                                                                                                              |
| `heiko.text.strip_ansi(s)`                                                                      | removes ANSI CSI/SGR escape sequences from command output                                                                                                                            |
| `heiko.text.list(items)`                                                                        | joins items in English (`""`, `"a"`, `"a and b"`, `"a, b and c"`)                                                                                                                    |
| `heiko.count.plural(n, one, many)`                                                              | `1 note`, `3 notes`; `many` is `one` with an `s` unless given                                                                                                                        |
| `heiko.count.tokens(n)`                                                                         | `900`, `184k`, `1.2M`, rounded down                                                                                                                                                  |
| `heiko.values.count(map)`                                                                       | how many keys                                                                                                                                                                        |
| `heiko.values.copy(value)`                                                                      | a deep copy; a list stays a list (`array({})`)                                                                                                                                       |
| `heiko.values.shallow_copy(value)`                                                              | a shallow copy preserving locked `array({})` metatables (safe where `table.clone` throws)                                                                                            |
| `heiko.values.copy_list(list)`                                                                  | a shallow copy of `list` marked as a JSON array                                                                                                                                      |
| `heiko.values.same(a, b)`                                                                       | deep structural equality (distinguishes empty `array({})` from `{}`)                                                                                                                 |
| `heiko.values.same_entries(a, b)`                                                               | deep key/value equality (treats empty `array({})` and `{}` alike)                                                                                                                    |
| `heiko.values.is_array(value)`                                                                  | whether a table is a list                                                                                                                                                            |
| `heiko.values.contains(list, value)`                                                            | whether `list` holds `value`                                                                                                                                                         |
| `heiko.values.opt(value)`                                                                       | normalizes `json.null` to `nil`, leaving every other value untouched                                                                                                                 |
| `heiko.values.strip_nulls(value)`                                                               | recursively drops `json.null` (omitting null fields, compacting arrays) while preserving `array({})` metatables                                                                      |
| `heiko.values.sorted_keys(map)`                                                                 | deterministic sorted array of `map`'s keys                                                                                                                                           |
| `heiko.store.get(key)`, `get_many(keys)`, `list(prefix, opts?)`, `search(prefix, query, opts?)` | with `uses.store`: awaited reads, batch lookup, range/reverse scans (`{ from?, to?, limit?, reverse? }`), and full-text keyword or regex (`{ regex?, limit? }`) search               |
| `heiko.store.app`                                                                               | store handle for the plugin's app-wide store across projects                                                                                                                         |
| `heiko.store.put(key, value)`, `delete(key)`                                                    | writes, given: they land when the step ends                                                                                                                                          |
| `heiko.store.commit({ expect, put, delete })`                                                   | awaited atomic compare-and-swap commit (`json.null` expects an absent key)                                                                                                           |
| `heiko.store.transact(fn, opts)`                                                                | optimistic CAS retry loop over pure store mutations (`tx.{get, list, put, delete, bump}` with read-your-writes and deep-copied `expect`)                                             |
| `heiko.store.bump(key?, by?)`                                                                   | atomically increments `key` (default `"rev"`, by `1`) via CAS and returns the new value                                                                                              |
| `heiko.store.of(project)`, `projects()`                                                         | store helpers for `project` in a job, and awaited list of `{ id, name }` projects (`uses.chats`)                                                                                     |
| `heiko.search.upsert(id, fields, opts?)`, `delete(id, opts?)`, `clear(opts?)`, `reindex(docs, opts?)` | with `uses.search`: Tantivy full-text BM25 index writes, given and committed together at step end (`opts = { namespace? }`)                                                     |
| `heiko.search.query(text, opts?)`                                                               | with `uses.search`: awaited BM25 full-text query returning `{ { id, score, snippet? }, ... }` (`opts = { limit?, fields?, namespace?, filter? }`)                                    |
| `heiko.search.namespace(name)`, `app`, `of(project)`                                            | scoped namespace handle, app-wide index, and per-project index in a job (`uses.chats`)                                                                                               |
| `heiko.files.*`                                                                                 | with `uses.files`: awaited wrappers for `read`, `list`, `image`, `frontmatter`, `roots`, `remote`, `decode_path`, `repositories`, `repository`, `write`, `remove`, `rename`, `mkdir` |
| `heiko.files.normalize_remote(url)`                                                             | pure canonicalization of a Git remote URL or path (`github.com/o/n`, `[::1]/o/n`, `/srv/r`) matching `remote`                                                                        |
| `heiko.http.request(request)`                                                                   | with `uses.network`: awaited HTTP request returning `(response, nil)` or `(nil, error)`; never raises                                                                                |
| `heiko.time.format(at)`, `parse`, `duration`                                                    | awaited host local-time formatting (`YYYY-MM-DD HH:MM`), parsing, and duration parsing                                                                                               |
| `heiko.time.parse_duration(text)`                                                               | pure duration parser (`60s`, `15m`, `2h`, `3d`) returning whole positive seconds or `nil`                                                                                            |
| `heiko.time.valid_wake_name(name)`                                                              | pure wake-up / schedule identifier check (`^[a-z][a-z0-9_-]*$`, 1..40 bytes)                                                                                                         |
| `heiko.time.check_horizon(at, now, shown)`                                                      | pure horizon check against `[now + SOONEST, now + FURTHEST]` (`SOONEST = 60`, `FURTHEST = 366 * 86400`)                                                                              |
| `heiko.decide.valid_p(p)`                                                                       | whether `p` is a finite probability in `[0, 1]` (rejecting `NaN` and `inf`)                                                                                                          |
| `heiko.decide.ask(request)`                                                                     | with `uses.decide`: `(answers, cost)` or `(nil, why)`; never raises                                                                                                                  |
| `heiko.decide.scores(request, ids)`                                                             | array of probabilities in `[0, 1]` for `ids` in order, plus `cost`; or `(nil, why)`                                                                                                  |
| `heiko.decide.scores_all(items)`                                                                | parallel batch of `{ request, ids }` via `heiko.all`, returning `{ { scores, cost, error }, ... }`                                                                                   |
| `heiko.infer(request)`                                                                          | with `uses.infer`: `{ ok, value, error, reason }`; with `tools`, `value` is `{ text, calls }`                                                                                        |
| `heiko.infer_all(requests)`                                                                     | parallel batch of single-shot `infer` requests via `heiko.all`, returning envelopes in order                                                                                         |
| `heiko.find_model(models, wanted)`                                                              | first entry in `models` matching `wanted` by `id`, `family`, or `tier` (mapping `luna`<->`fast`, `sol`<->`balanced`, `astra`<->`deep`)                                               |
| `heiko.compaction.window_of(view, settings)`                                                    | effective context window (`settings.window` when positive, else `view.window`)                                                                                                       |
| `heiko.compaction.overfull(tokens, win, res)`                                                   | whether `tokens` exceeds `max(win - res, 0)`                                                                                                                                         |
| `heiko.compaction.backoff_turn(turn, fails)`                                                    | exponential turn backoff (`turn + min(2 ^ fails, max_backoff)`)                                                                                                                      |
| `heiko.compaction.cut_tail(messages, keep)`                                                     | finds `{ first_kept, split, turn_start? }` keeping `keep` recent tokens without splitting tool results                                                                               |
| `heiko.compaction.format_call_args(call)`                                                       | formats call arguments as `k=v, ...` in `call.order` (or sorted keys), plus `format_call_json(call)`                                                                                 |
| `heiko.compaction.transcript(messages, opts)`                                                   | serializes messages into flat conversation text with customizable role/call/result labels and truncation                                                                             |
| `heiko.now(env)`, `heiko.now_ms(env)`                                                           | the step's time in Unix seconds or milliseconds                                                                                                                                      |

The text functions count characters, not bytes (except `cut_bytes`).
`heiko.store`, `heiko.files`, `heiko.http`, `heiko.time`, `heiko.decide`,
and `heiko.infer` await, so only a hook may call them, and what they answer
may be stale by the next await.

### `heiko.ui`: what views are made of

Plain tables, drawn by heiko on the computer and on the phone:

- `ui.text(text)`, `ui.rich(text)` (with `` `code` `` and `**bold**`),
  `ui.mono(text)`
- `ui.badge(text, hot)`: a count; `hot` when it needs the person
- `ui.num(text)`: a number that is data, such as `5 checked` or a time
- `ui.say(text)`: what is said to the person, large, as the chat's
  prose, with `` `code` ``
- `ui.rows({ { "key", "value" }, ... })`, or `ui.rows({ key = value })`
- `ui.list({ ... })`, `ui.stack({ ... })` (one under another),
  `ui.row({ ... })` (side by side); strings in them are text
- `ui.code(lang, text, { first_line = 1 })`: highlighted code; with
  `first_line`, its lines are numbered
- `ui.toned(text, tone, mono)`: a line in a tone (`"neutral"`,
  `"good"`, `"warn"`, `"bad"` or `"info"`); `"neutral"` dims it
- `ui.heading(text)`: a small quiet label over a group;
  `ui.title(text, subtitle?)`: a page's title where it has no bar;
  `ui.markdown(text)`; `ui.pill(text, mono)`: a word in an outline, a
  kind or a column, in the code face with `mono`
- `ui.header(title, { meta = { ... }, actions = { ... } })`: first in a
  page's view, the page's bar: `title` the last crumb, `meta` at its
  right (`ui.num`, a `ui.status` with its total; a string or a number
  is one `ui.num`), then the `actions`, such as buttons. Anywhere else,
  a section's title with them at its right
- `ui.bars(lit, { total = 20, look = "calm", marks = { 6, 16 }, labels = { { at = 16, text = "compacts" } } })`:
  a measure as `total` bars (20 when not given), the first `lit` lit;
  `look` is `"calm"` (it only informs) or `"hot"` (it warns); `marks`
  are the places, from 0, of bars drawn as thresholds, and `labels`
  small print under them, each from the bar at the place `at`
- `ui.status(state, count, label)`: a state as its icon: `"working"`,
  `"done"`, `"met"`, `"stopped"`, `"ask"`, `"ready"`, `"flagged"`,
  `"held"`, `"goal"` or `"idle"`, with `count` beside it when it is
  more than one; `label` names it for who cannot see the icon. A state
  is never a word
- `ui.change(title, { id, mono, named, trailing = { ... }, page, plugin, params, action, args })`:
  a change, an issue or a rule as one row, `id` before it in quiet
  mono (or an outlined tag when `named = true`) and `trailing` pieces
  at its end; a click opens `page` or carries out `action`. Several in
  a `ui.card` are one list
- `ui.rule_row({ name, text, checks, example, total, marks, labels, state, count, actions })`:
  a rule of the constitution as its row
- `ui.server({ state, name, command, actions, children })`: a server as
  its row, its tools (`ui.tool(name)`) and its entry under it
- `ui.note({ title, pill, links, age, text, page, plugin, params, action, args })`:
  a note as its row: its title, its kind, how many link it and how old
  it is, and its first line
- `ui.setting(label, { ... })`: a setting, what it decides and its
  control at the right
- `ui.search(id, { placeholder, submit, focus })`: the field a list is
  searched with
- `ui.line({ ... })`: pieces on one non-wrapping line, truncating when
  narrow
- `ui.step({ tool, kind, subject, receipt, state })`: a call made
  inside another, as a row of the feed: its tool in the color of its
  `kind` (`"look"`, `"search"`, `"change"`, `"run"`, `"reach"` or
  `"people"`), what it was about (a path, a command), what came back
  (`"29 lines"`), and its `state` (`"done"`, `"running"`, `"failed"`,
  `"waits"` or `"stopped"`)
- `ui.figure(text)`: a measured number set large
- `ui.icon(name, tone)`: one of heiko's icons by name, such as
  `"memory"`, `"check"` or `"sub-agent"`
- `ui.table({ "head", ... }, { { piece, ... }, ... }, { widths = { 1, 4 } })`:
  a header over rows of pieces or strings; `widths` are the columns'
  shares of the width. With no head (`{}`), rows only
- `ui.scroll({ ... }, height)`: pieces that scroll past `height` rems
- `ui.rule()`, `ui.empty(text)`, `ui.spacer()` (room that pushes what
  follows in a row to its end), `ui.card({ ... })` (pieces in a box of
  their own)
- `ui.gap(size)`: room between two pieces one under another; `size` is
  `"small"`, `"medium"` (when not given) or `"large"`. A `ui.header`
  after other pieces has room over it already, so sections need none
- `ui.keys(id, { "up", "enter", "1" }, action, { ... }, { through = { "escape" }, focus = n })`:
  an area that takes the keys. While it has them, each of its keys
  carries out `actions[action]` with `{ key, field = false }`; in a
  field inside it, the `through` keys still come, with `field = true`.
  A click outside its fields gives it the keys, and so does a new
  `focus` number: keep the number in the model and raise it to move
  the keys there once. `ui.input`'s `focus` does the same for a field
- `ui.diff(text, path)`: a unified diff, its lines numbered, colored as
  `path`'s language
- `ui.marked(text, { { from, to }, ... })`: one line of code with parts
  of it marked: a line a search found, and where. `from` and `to` are
  the first and last byte of a part, from 1, as `string.find` gives them
- `ui.terminal(id, text, { cols = 80, rows = 24, live = false, fold = true })`:
  what a program wrote, escapes and all, on a terminal heiko keeps under
  `id`; with `fold`, it shows a few rows until the person opens it
- `ui.ticker(id, since, stopped)`: the time since `since` (milliseconds
  since 1970), counting until `stopped` is given; keep `since` in the
  model
- `ui.due(id, at)` and `ui.ago(id, at)`: live countdown (`in 5m`, then `now`)
  or elapsed time (`5m ago`) for `at` (milliseconds since 1970)
- `ui.image(blob, mime, project, height)`: a blob `cmd.blobs.put_file`
  kept in the project with the id `project` (`env.run.project`),
  `height` rems tall; the interface asks for its bytes once and keeps
  them
- `ui.graph(nodes, edges, height)`: a small map of nodes
  (`{ id, label, x, y, tone, focus, page }`, `x` and `y` from 0 to 1)
  joined by `{ from, to }` edges
- `ui.board({ { id, title, cards = { { id = "td-1", children = { ... } } } } }, action)`:
  columns of cards; dragging a card to another column carries out
  `actions[action]` with `{ card, from, to }`, the card's id and the
  two columns'. Too narrow for its columns, as on a phone, it shows
  them as tabs, so give each card a button for what a drag would do
- `ui.section(id, title, { ... }, { open = true, small = false, lead = { ... } })`:
  a heading that opens and closes what is under it
- `ui.tabs(id, { { label = "All", badge = 3, hot = false, children = { ... } }, ... }, { before = { ... } })`:
  one tab shown at a time; a tab may also be `{ "label", { ... } }`, and
  `before` places pieces (such as `ui.search`) beside the tabs
- `ui.button(label, action, args, kind, icon, size, wide)`: carries out
  `actions[action](args, model, env)` on the run's model, then draws `view`
  again; `kind` is `"primary"` (the one thing to do, once a view),
  `"plain"` (when not given) or `"ghost"` (a word in a bar or a row),
  and `icon` one of heiko's icons, alone when `label` is empty. `size`
  is `"small"` (in a row or a card's foot), `"medium"` (when not given:
  in a bar or on a page) or `"large"` (on an end card; a finger's
  height on a phone). With `wide` true, the button takes the whole width
- `ui.segments(choices, picked, action, args)`: a labelled choice, its
  `choices` side by side in one outline, the one whose value is
  `picked` raised. A
  choice is a string, or `{ label = "refuse", value = "block" }`; a
  string's value is the string. A click carries out `actions[action]`
  with `args` and the choice's `value`
- `ui.qr(text, { size = 200 })`: `text` as a QR code for a phone's
  camera, `size` pixels wide
- `ui.input(id, { placeholder = "...", multiline = true, submit = "action" })`:
  a text input; Enter carries out `submit` with `{ text = ... }` and
  empties it, or keeps what it holds with `keep = true`
- `ui.modal(title, { ... }, { dismiss = "action" })`: a panel over the
  page; return it from `view` only while it should show
- heiko keeps where the person left a section or tabs, and what they
  typed in an input, under its `id`, on every device and across
  restarts
- `ui.link(label, page, { plugin = "...", params = { ... } })`: opens
  one of its pages, or another plugin's
- `ui.switch(label, detail, on, action, args)`: a switch, `on` or off,
  that carries out `actions[action]` with `args` when flipped
- `ui.status_line(text, detail)`: the run's line in its list of
  plugins, from `view`: words about data, where `ui.status` is a state

App-level views returned from `app()` may also populate:

- `app.repo_kind`: `{ kind, title, page, new?, empty?, place? }`, a sidebar
  section for a repository kind.
- `app.kind_rows`: `{ [project] = { end?, line? } }`, trailing status node
  and sub-line for a repository in its kind's sidebar section, by the id
  of the project it is: each of heiko's own repositories of a kind is a
  project of one repository, whose id is given, never its name
  (`cmd.files.repositories()` says each repository's `project`).
- `app.waiting`: `{ groups = { { name, run?, items = { ... }, away? } } }`,
  pending items waiting on the person for desktop/phone notifications.
- `app.run_status`: `{ [project] = { name?, state, tone? } }`, app-backed
  run status line entry for the runs of the project with that id.

`view` is drawn after each step that changed the model, from a frozen
copy of it: `view(model, env)` reads, and cannot change the model nor
await. What it returns goes in these places:

- `status`: a `ui.status_line(...)`, the run's line in its list of
  plugins.
- `note`: a piece shown in the run's conversation, where the run is
  when the note first appears; a different note later shows where the
  run is then, and the earlier one stays.
- `notes`: `{ [key] = piece }`, notes that stay put: each shows where
  the run is when its key first comes, and is drawn again there as it
  changes, as a note answered or opened.
- `page`: pieces shown on the plugin's own page, from its newest run;
  buttons there act on that run.
- `banner`: pieces across the top of the run.
- `inspector`: pieces in the run's inspector, beside the transcript.
- `pane`: `{ title, fresh, body }`, the run's pane beside the transcript:
  its bar says `title`, and it opens by itself when `fresh`, a number,
  grew since the run was last drawn. Only one plugin's draws, the first
  by name.
- `band`: pieces just above the composer.
- `doing`: text, what the run is doing now, after "working, turn N" in
  its header while it is live, as the step in progress. Only one
  plugin's shows, the first by name.
- `composer`: pieces in the composer's place, while the run goes on: a
  form the run waits on. Only one plugin's draws, the first by name;
  the composer comes back once none does.
- `composer_answer`: `{ placeholder, action, args? }`, while the run
  goes on and waits on the person's own words: the composer stays, says
  `placeholder`, and what the person sends from it goes to the plugin's
  `action` with `args` and `text`, not to the run (heiko-ask's own
  answer). Only one plugin's counts, the first by name.
- `row`: `{ line, count?, tone?, icon?, phone_line?, waits? }`, the
  run's line under its title in the sidebar; `tone` is `"good"`,
  `"warn"` or `"bad"`, `icon` one of the interface's icons, and
  `phone_line` the line on a phone, when it differs. `waits`, `{ line,
  prompt?, answer? }`, words the run's item in the inbox once the run
  rests: `line` is the item's line, `prompt` the bold line of a stopped
  run's card, and `answer`, `{ label, action, args?, said? }`, the
  plugin's own first answer there, one of its `actions` carried out on
  the run; `said` is what the inbox's Done tab says once it was given.
- `calls`: `{ [call_id] = { subject?, receipt?, action?, waits?, line?, badge?, body?, stat?, mark?, reason?, dropped?, cut? } }`,
  what a view says of a call, live. On its own tool's call, `subject`,
  `receipt` and `action` replace its step's (`action = false` takes the
  step's away), and `line = false` leaves the call no line. On any
  call, `badge` sits beside its line, `body` under it, and `calls.stat`
  (`{ name, state, tone? }`) supplies a summary stat for the branch
  compare screen (such as test pass/total counts). `mark =
  "blocked"` (with the `reason` the model got) or `"flagged"` marks the
  card so, as the phone and the run's review list show it. `dropped =
  "result"` or `"call"` shows that a rewrite cut its result or dropped
  it. `cut = { kept, lines, archive, tokens_before, tokens_after, cost }`
  says an output reached the model cut: the lines it kept of how many,
  where the whole output is, and the tokens before and after; its card
  shows both.
- `messages`: `{ [text] = pieces }`, how a person's message whose text
  is exactly `text` draws, such as a command the plugin read, or a
  message it sent with `heiko.continue`; `ui.stack({})` draws nothing.
- `asks`: what the run asks the person, in words: its row says so, and
  a notice shows it while heiko's window is not in front.
- `plan`: `{ name, value }`, a field of the run's plan, as
  `{ name = "reasoning", value = "high" }`, shown as the plugin's.
- `plan_steps`: pieces shown as the plugin's step on the Plan screen.

A plugin that picks the effort says so under the effort picker's Auto
(`picker_auto`) with `picker_auto = { decide = "...", no_decide = "..." }` in its
declaration: the first with a decider key saved, the second without.

A button whose action starts with `heiko.` asks heiko, not the plugin, on
the run the tree is drawn in (or its page shows):
`ui.button("Ship it", "heiko.send", { text = "ship it" })` sends the next
message; `heiko.steer` cuts into a turn going on; `heiko.composer` puts
`text` in the composer; `heiko.start` (`{ project, repo?, text }`) starts
a run with `text` in the project with the id `project`, in its
repository named `repo`, or in its first when it names none;
`heiko.alert` shows `title` and `message`; `heiko.details` opens the run's
details; `heiko.pane` opens the run's pane; `heiko.open_run` opens the run
`run`; `heiko.cancel` stops the run, as its Stop button does. An action of the
plugin's own may end in one of them as well: it gives `heiko.give(heiko.cmd.interface("composer", { text = "..." }))`, and once what
it did to the model is kept, heiko does that on the action's run.

A plugin's `commands` are slash commands in the composer's menu, each
with its `description`, what follows it (`args`, such as
`"<version>"`) and an `icon`. Typed in a chat, `/name text` runs
`run(text, model, env)` on that chat's model, as an action does. Typed
outside a chat, it runs with `env.run.id` empty and an empty model: what it
keeps is dropped, and `heiko.give(heiko.cmd.interface("send", { text }))` starts a chat
with `text`. In tests,
`run:action("/name", { text = "..." })`. A chat started with `/name
text` takes its title from `text`, its leading `--flag value` pairs
dropped.

While a command is written, its `popover` shows above the composer:
`popover = { decide = pieces, no_decide = pieces }`, the second without a
decider key (it defaults to the first). What its inputs say reaches `run`
as `env.drafts`, by input id; an input whose `submit` is `"heiko.submit"`
sends the composer on Enter and keeps what it says. In tests,
`run:action("/name", { text = "...", drafts = { id = "..." } })`.

An action of a plugin with `uses.decide`, a button's or a page's, may
await `cmd.decide` too, the host's, and has a tool's time for it.

A plugin's `jobs` are work it does by itself while heiko runs: each
`run(_, model, env)` once `every` seconds passed since it last ran (at least 1),
heiko's restarts or not, shown with the person's other jobs. One that
runs more often than every minute is a tick: it is not shown, and when
it last ran is kept only while heiko runs. Its `model` is its own,
kept from run to run; `env.run` is empty, and it has no `env.project`. A job reaches what the
plugin's other hooks outside a run do: HTTP to its hosts, and `infer`
with `uses.model`. A new job is new reach. In tests, `run:job(name)`.

With `uses = { chats = true }`, a job reaches every chat: `heiko.await(cmd.projects())`
lists the ids of the projects the plugin keeps a store in, `cmd.stores(project)`
is one's store, as `cmd.store` is in a hook (`heiko.await(cmd.stores(project).get(key))`,
`heiko.give(cmd.stores(project).put(key, value))`), and
`heiko.await(cmd.chats.wake(run, text))` starts a turn of the chat `run`
on heiko's message `text`. It answers `"started"`, `"busy"` when a turn of the chat is going, or
`"gone"` when the chat takes no more messages, and fails when the turn
could not start; what the job wrote to its stores is kept just before,
as the turn may read them. `uses.chats` is new reach: the plugin starts
turns, which cost.

A plugin with `nav`, `{ label, icon? }`, has an entry in the sidebar that
opens its page; `icon` names one of the interface's icons.

### A project: its repositories, store, pages and chats

A project is what the sidebar's switcher selects, and the scope of
everything a plugin keeps and draws: its store, its pages, its entry in
the sidebar, its settings' copy. It holds one or more repositories. A
project is known by its id, a string heiko gives it once: its name can
change, so a name is never a key. A repository belongs to exactly one
project.

- In a run, `env.run.project` is the id of the run's project and
  `env.run.repos` the repositories the run works in, `{ id, name, path }`
  each (`path` its checkout), its home first: the repository it started
  in. There is no `env.run.repo`.
- In a hook of a project outside a run (`project_data`, a page of the
  project, an action from one, `recover`), `env.run` is
  `{ project, repos }` with all the project's repositories, in the
  project's order.
- In both, `env.project` is `{ id, name, repos }`: the project's id, the
  name the switcher lists it under, and all its repositories. `app`,
  `setup`, a page of the app and a job have no project, and no
  `env.project`.

With `uses = { store = true }`, a plugin keeps a store in each
project, apart from heiko's and from every other plugin's and from its
own in any other project: keys and
JSON values. Reads are awaited, `heiko.await(cmd.store.get(key))` (`nil`
when the key is not there) and `heiko.await(cmd.store.list(prefix))`
(each `{ key, value }`, in key order); writes are given,
`heiko.give(cmd.store.put(key, value))` and
`heiko.give(cmd.store.delete(key))`. A read after a write sees it. The
store is shared by every run in the project, whichever of its
repositories each works in, and taken a step at a
time: a step's writes are kept when it ends, all of them or, when it
fails, none. Across an await, another run may write. So a hook that
reads, then writes, as claiming something does, reads again after any
await between the two. A store is new reach.

```luau
local function claim(id, env)
  local item = heiko.await(cmd.store.get("item/" .. id))
  if item == nil or item.claimed then
    return false
  end
  item.claimed = env.run.id           -- no await since the read
  heiko.give(cmd.store.put("item/" .. id, item))
  return true
end
```

`pages` are the plugin's pages of a project: each `page(params,
model, env)` returns a view tree, `params.project` the project's id, its
store in `cmd.store`, and `env.run.decide` whether a decider key is saved. A
page is a hook: it may await its store and files. A run's view
links to one of them with `params.project`:
`ui.link("Review", "rules", { params = { project = env.run.project } })`. `project_nav`, `{ label, page, icon? }`, is its entry under
each project in the sidebar, opening that page of that project; `project_data(_, model, env)`
returns what the entry shows, `{ nav = { detail? } }` among it:
`detail` is a count (`"8 notes"`), which the row draws as a quiet
number, and nothing on the row asks for attention. Its `project_data.composer`, `{ placeholder, prompt }`, is a
suggestion for the next run there: the empty composer of a new run says
`placeholder`, and Tab puts `prompt` in it. The first active plugin's
shows. A page's buttons and inputs carry out the plugin's `actions`
in that project, on its store there, with the page's own params in
`args.params`. Its links to its own pages (`ui.link(label, page, {
params })`) open them of that project.

`recover(input, model, env)` is called once as heiko starts, in each
project, with `input.runs`, the runs heiko found cut off when it last
closed: what the plugin keeps for them it lets go of there.

A plugin that keeps a project's issues has two more hooks of a project,
each on its store there. `run_started(input, model, env)` is called as
each run of the project starts, with `input = { run, issue?, parent?,
text, repo }`: `issue` is the id the run was started on (nil for a new
issue), `parent` the run it is a fork of, `repo` its home by name. It
adds the run to that issue, or makes one, and returns the issue's id as
a string; nil leaves the run to the next plugin. A fork works on its
parent's issue whatever the hook returns. `run_landed(input, model,
env)` is called as a run lands, with `input = { run, repos }`, the names
of the repositories it landed in. The plugin's `project_data.issues` is
the project's issues as heiko shows them: `{ columns = { { id, title }
}, issues = { { id, title, description, column, priority, maker
("person" or "agent"), made_in?, created?, runs, waits_on, blocks, tags,
shown_by? } }, moves = { { id, issue, run?, to, title, line, confirm = {
label, action, args }, refuse = { label, action, args } } }, filters = {
{ id, label } }, views = { { label, page, params? } }, save? }`. `save`
and a move's `action`s name the plugin's own `actions`, carried out in
the project (`save` with `{ text }`); a view opens one of its pages
there.

What waits on the person's decision is an item in the project's inbox,
never a mark on a sidebar row. `project_data.inbox` is the plugin's
items there: `{ { id, icon or status, title, line, at?, run?, issue?,
detail?, prompt?, actions?, open? } }`. `id` is the item's own and
stays the same while the thing waits; `icon` names one of the
interface's icons, or `status` a state (`"asks"`); `title` says whose
it is and `line` what waits; `at` is when, in seconds; `run` names the
run it holds, which makes it that run's one item, and `issue` the issue
it is about; `detail` is a tree drawn beside the list; `prompt` is the
bold line of its card of answers; each of `actions` is `{ label,
action, args?, primary?, said? }`, one of the plugin's own `actions`
carried out in the project, `said` being what the Done tab says once
that answer was given (`"You sent it back"`); and `open` is `{ label,
page, params? }`, one of its pages of the project. List an item while
the thing waits, exactly one per thing, and leave it out once it is
answered: every answer on the card must take the item away. The same
list in what `app` returns (`app.inbox`) is not one project's and shows
in every project's inbox, its actions carried out with no project. In
tests, read it from `run:project_data().inbox` or `run:app().inbox`,
carry an action out with `run:action(action.action, action.args)`, and
draw `detail` with `t.screen` at both sizes.

With `uses = { chats = true }`, hooks and actions start or steer chats
directly via Elm commands: `local started = heiko.await(heiko.cmd.chats.start{
project?, repo?, text })` starts a chat and returns `{ run, project, repo }`.
`project` is a project's id, the hook's own when it names none; `repo` is
one of that project's repositories, by name. With no `repo`, a chat in the
hook's own project starts in the hook's repository (a run's home, else the
project's first), and one in another project in that project's first. A
`repo` that is not the project's, and a project heiko does not list, are
refused. With `issue`, an issue's id, the chat works on that issue; with
none, on a new one. `heiko.await(heiko.cmd.chats.steer{ run, text })`
says `text` to the chat `run`, cutting into a turn going on, and returns
`{ run }`.

A tool asks the person first by awaiting `local ans =
heiko.await(heiko.cmd.allow{ title, text? })`: the run shows an Allow/Deny
card (on phones too), and the first answer resolves the await with
`{ allowed = bool, reason = string }`; a run that ends first raises an error
and withdraws the card.

A tool asks the person a form by mutating `model` (with `env.run.call`) so
`view` draws the form, under the call's row in `calls[call].body` (with
`waits = true`) or in `composer`, then awaiting `local reply =
heiko.await(heiko.cmd.ask{ questions })` (one to four questions, each
`{ question, header, options = { { label, description, preview } },
multi_select, other }`). A UI action delivers the person's response with
`heiko.await(heiko.cmd.answer{ call, answers })` (or `{ call, declined = true }`);
the first valid answer resumes the awaiting tool directly with `{ answers }`
or `{ declined = true }`, and invalid or duplicate answers raise in the action.
A run cancelled first ends the awaiting call with an error.

### Files and blobs

With `uses = { files = { "workspace", "~/Pictures" } }`, a plugin's tools
read the folders it names, read-only: `"workspace"` the run's own, `"~"`
or `"~/x"` under the home folder, or an absolute path. In a tool's
`call`, a path is relative to the run's workspace, `~/` from home, or
absolute, and is read where it really is: through `..` or a link it
must still land in one of the folders. Each read is awaited:
`heiko.await(cmd.files.read(path))` gives the
text, `{ bytes = true }` the bytes in base64 and `limit` the most bytes
it reads (8 MiB without one); `cmd.files.list(path)` what a folder
holds, `{ name, dir, size }` each; `cmd.files.image(path)` its `size`
and, when heiko draws it, its `mime`, `width` and `height` (none for an
SVG). `cmd.blobs.put_file(path)` keeps a file of at most 8 MiB in the
run's project and gives `{ id, digest, size_bytes }`, for
`ui.image`: its bytes never pass through the plugin. Each folder is new
reach.

`cmd.files` reaches the same folders in `start` and `app` (below).
`"skills"` names the person's skills folder as the host has it
(`~/.agents/skills`), `"package"` the plugin's own folder when it is one
of heiko's own, and `"data"` heiko's data folder, each with folders in it
as `"package/x"`; `cmd.files.roots()` says where each one named is.
`cmd.files.frontmatter(path)` reads a Markdown file's YAML frontmatter,
between `---` lines at its start: `{ keys, body }`, each key
`{ key, kind, text }` in order (`kind` is `string`, `integer`, `float`,
`boolean`, `null` or `other`, `text` the value as written), or
`{ error }` when it has none or is no mapping.

A folder named `{ "data/x", write = true }` is written too, each write
given: `heiko.give(cmd.files.write(path, text))` writes a file whole or not at all, making
the folders it is in; `cmd.files.remove(path)` removes a file or an
empty folder; `cmd.files.rename(from, to)` moves one, in place of a file
there; `cmd.files.mkdir(path)` makes a folder. A path is written where
it really is, and nothing past the written folders, nor the folder
itself, is. `"repository"` names heiko's own folder for one repository,
beside its rules: in a run, the run's home repository's; in a hook of a
project outside a run, the project's first repository's. A plugin's own
folders, `"data/<name>"` and `"repository/<name>"`, are written with no
Allow, and any other it writes waits for an Allow of its own.
`cmd.files.repository(name)` is that folder of the repository `name`, or
`nil`: in a hook with a project, of each of the project's repositories;
outside one (a job, an action of the app), of each repository heiko
has. A `"repository/..."` folder is reached in each of them by that
path: in the other repositories of the hook's project, and outside a
project in every repository. `cmd.files.repositories()` lists every
repository heiko lists, `{ id, project, name, folder, remote,
normalized }` each, `project` the id of the project it is in, for a
plugin whose `uses.files` names `repository`: those whose `project` is
`env.run.project` are the project's own. `cmd.files.remote(path)` is the
Git remote of the repository a folder it reads is in (a checkout, a
worktree or a jj repository), `origin` first: `{ url, normalized }`,
`normalized` its host lowercased and its path, with no scheme, user,
port or `.git`, or `nil`. `cmd.files` reaches `after_tool_result`,
`rewritten`, `turn_end`, `run_end`, jobs and actions too.

### The app: `app`, `page`, `setup`, `models` and listed commands

What a plugin keeps of the whole app, outside any run:

```luau
app = function(_, model, env)        -- no input: cmd.files as uses.files names
  local roots = heiko.await(cmd.files.roots())
  local found = heiko.await(cmd.files.list(roots.skills))
  return { count = #found, nav = { detail = #found .. " found" } }
end,
page = function(app, model, env)     -- the page `nav` opens
  return ui.stack({ ui.heading("Found"), ui.button("Open folder", "heiko.reveal", { path = "..." }) })
end,
commands = {                         -- in place of a table of commands
  list = function(app) return { name = { description = "...", args = "what to do", icon = "skill" } } end,
  run = function(name, text, model, env) heiko.give(heiko.cmd.interface("send", { text = "/" .. name .. " " .. text })) end,
},
```

The host runs `app` as it draws the catalog, at most once a second; its
`nav` gives the sidebar entry's `detail`, a count, and its `inbox` what
of the app waits on the person. `page` draws in
place of the plugin's card on the plugins page, and its buttons are its
actions, run with no run and no project; `heiko.reveal` shows a folder
`uses.files` names in the file manager. `commands.list` gives the
composer's commands by name, and `run` carries one out. A test reaches
them with `run:app()`, `run:app_page(app)` and `run:commands(app)`, its
`spec.roots` saying where each folder is.

A page of `pages` is drawn outside any project too, as a page of
the app: a link that names no `project` opens it there, as `nav.page`
does, with `cmd.files` and the plugin's store of the app, and it is
drawn again as what `app` keeps changes. A page reads what the inputs
`drafts` names hold as `params.drafts`, drawn again as they change. A
button may name `heiko.open` (`{ page, params, project }`), and an action
give `heiko.give(heiko.cmd.interface("open", { ... }))`: one of the plugin's own pages,
of the project with the id `project` or of the app. What `app` keeps as `menu`, a piece, is drawn
in each project's menu, after its `project_menu` entry.
`ui.switch(label, detail, on, action, args)` is a switch whose flip
carries out `actions[action]`. A test draws a page of the app with
`run:app_page_of(name, params)`.

`setup(app, model, env)` gives one of heiko's own plugins' step of first-run setup,
`{ step, at, title, heading, detail, body }` (`at` is `"model"`,
`"before_repositories"` or `"after_repositories"`), drawn again of the
repositories picked so far, `env.run.picked` (`{ name, id, folder,
remote }` each); `run:setup(app, picked)` in a test. `models(app)` its
section of the Models screen. Their buttons may name `heiko.copy` (`text`,
and a `url` to open after), `heiko.open_url` (an `https` one) and
`heiko.setup_done`. Outside a project, `cmd.store` in `app`, a page of
the app, its actions and a job is the plugin's store of the app. A test
reaches them with `run:setup(app)`, `run:models(app)`, and a forge's
hooks with `run:forge(name, input)`.

### Settings

What the person can set lives in `settings`:

- `schema`: a JSON schema of an object, its properties each a boolean,
  a string (with an `enum`, a choice), a number, an integer, or an
  array of strings with an `enum` (a choice of several). Nothing is
  saved that it does not accept, and it takes no keys beyond its
  properties.
- `default`: the values before anything is set.
- `view(settings, model, env)`, optional: the plugin's own settings
  page, drawn from `heiko.ui` of a frozen copy of the model; it cannot
  await. Without it, heiko draws a form from `schema`.

The page is drawn in the plugin's pane on the Plugins screen, and in a
chat's side panel. Three pieces are bound to a key of the settings
(dotted for a table inside: `limits.max`), and changing one saves it:

- `ui.toggle(key, label)`: a switch, for a boolean.
- `ui.choice(key, options, { multi = true })`: one of `options`, or
  several.
- `ui.field(key, { kind = "number", placeholder = "..." })`: a line of
  text, or a number; Enter saves it.

The person sets them everywhere or per project. A value the schema
no longer accepts gives way to the defaults, and the pane says so.

### Modules

`src/<module>.luau` is `require("<module>")` in `src/plugin.luau`, the
two side by side: `src/` has no folders of its own. A module may require `heiko` and the plugin's other modules, as long as no two
require each other, however far around. `plugin`, `heiko` and any name
starting with `heiko_` are taken. A plugin cannot require another
plugin's modules: what plugins share is the standard part of `heiko`.

### A lifecycle: `heiko.machine`

Anything that goes through steps (a sign-in, an import, an approval)
is one machine, not flags kept beside each other. The bugs it rules
out: a step nobody wrote (a failure that never lets a new try start),
a field left from a step before (an error shown after it was fixed),
and an old answer written over a newer one.

```luau
local gate = heiko.machine({
  states = { idle = {}, waiting = { "change" }, refused = { "change", "why?" } },
  initial = { state = "idle" },
  on = {
    ask = { idle = function(_, e) return { state = "waiting", change = e.change } end },
    refuse = { waiting = function(s, e) return { state = "refused", change = s.change, why = e.why } end },
  },
})
model.gate = gate:step(model.gate, { event = "ask", change = "v1.2" })
```

- A state is a plain table, `{ state = "<name>", ... }`, with exactly
  the fields its entry in `states` lists (`name?` may be absent): keep it
  in `model` or the store, as any value. `step` refuses one out of
  shape, so a field left over is an error the tests find.
- `machine:step(state, event)` gives the next state and its effects.
  `event` is a table whose `event` names it; `state` nil is `initial`.
  An event the state has no arm for changes nothing (a stale button, a
  late answer); `strict = true` makes that an error.
- An arm is a function of the state and the event, and touches nothing
  else: it returns the next state, and the effects to carry out, a list
  of names or `{ name, ... }` tables. The hook that stepped carries them
  out as commands: the machine decides, the hook does the asking and the
  writing.
- When an effect waits (on the model, on the decider, on HTTP), step its answer
  on the state as it is after the await, read again, never on the one
  from before it. A Stop pressed meanwhile has moved the state, and the
  answer is an event that state has no arm for: it changes nothing, and
  the Stop is not undone.

```luau
local function step(model, event)
  local next, effects = sign_in:step(model.sign_in, event)
  model.sign_in = next
  for _, effect in ipairs(effects) do
    if effect == "poll" then
      local ok, polled = pcall(heiko.await, cmd.http.request({ url = POLL_URL }))
      -- `model.sign_in` as it is now, read again by the step below.
      step(model, ok and { event = "polled", answer = polled.json } or { event = "refused", why = tostring(polled) })
    end
  end
end
```

- `on[event]` accepts single state keys (`idle = fn`), pipe-separated
  multi-state keys (`["idle|paused"] = fn`), and a wildcard (`["*"] = fn`,
  applying to every state without an explicit arm).
- `machine:is(state, name)`, `machine:handles(state, event)`,
  `machine:shape(state)`, `machine:tags()` and `machine:events()` read it.

## Tests

Each file under `tests/` is a list of cases; `plugin_test` and every
reload run them all. `t.run(spec)` is a fake run of the plugin, and its
hooks are methods on it. Its fakes answer the commands a hook awaits,
and carry out the ones it gives, so a case calls a hook and reads what
it left:

```luau
local heiko = require("heiko")
local t = heiko.test

t.case("what it checks", function()
  local run = t.run {
    now = "2026-10-09T10:00:00Z",  -- an ISO date: a Friday
    id = "r1", project = "p-1",    -- the run's id and its project's id, else "test"
    project_name = "heiko",        -- env.project.name, else the project's id
    run_repos = { { id = "r", name = "heiko", path = "/heiko" } },
                                   -- env.run.repos, home first; else the one repository "test" at "/test"
    project_repos = { ... },       -- env.project.repos, else the run's
    settings = { ... },            -- else the defaults
    state = { ... },               -- the model, else {}
    tools = { read = "text" },     -- what cmd.tool answers, by name (declared in uses.tools)
    infer = function(req) return { ok = true, value = ... } end,
                                   -- single-shot cmd.infer or infer{ tools }' rounds (fn or list)
    measure = function(rw) return { before = 1000, after = 500 } end,
    archive = { path = fn, write = fn }, -- or leave nil to record into run.archive
    allow = { allowed = true, reason = "" }, -- cmd.allow fake; recorded in run.allows
    ask = { answers = { ... } },   -- cmd.ask fake (or use run:begin_tool); recorded in run.asks
    chats = { start = fn, steer = fn }, -- cmd.chats.start/steer fakes; recorded in run.chats
    store = { ... },               -- the store's keys to start from
    transcript = { ... },          -- what cmd.transcript() answers, with uses.transcript
    models = { ... },              -- env.models, else none
    decide = { ask = function(req) return answers, cost end },  -- what cmd.decide answers, else it fails
    http = function(request) return { status = 200, json = { ... } } end,  -- cmd.http.request
    secrets = { github = true },   -- which secrets are set
    offset = 3 * 3600,             -- the host's seconds from UTC, else 0
    stores = { other = { ... } },  -- a job's cmd.stores, by project id; the run's own is under its project's
    wake = "started",              -- what cmd.chats.wake answers: a value, or a function of run and text
    job_state = { ... },           -- a job's own model, else {}
    files = { ["plot.png"] = { size = 120, image = { mime = "image/png", width = 4, height = 3 } },
              ["notes.md"] = "text" },  -- what cmd.files reads, by path; a blob is its path
    roots = { data = "d" },        -- what cmd.files.roots() answers
    remotes = { ["."] = "git@host:o/n.git" },  -- cmd.files.remote, by path
    repositories = { heiko = "r" },  -- cmd.files.repository, by name
    repos = { { name = "heiko", folder = "/f", remote = "..." } },
                                   -- cmd.files.repositories(); `project` is the run's unless given
    -- For `infer{ tools }`, pass a list of rounds in `infer` instead:
    -- infer = { { calls = { { name = "note_search", args = {} } } }, { text = "done" } },
  }
  t.equal(run:before_tool { name = "exec_command", args = { cmd = "ls" } }, nil)
end)
```

- `run:tool(name, args, call)` (`call` is `env.run.call`, `"call_1"`
  when not given; for `heiko.reply(text, data)` it gives `text, data`),
  `run:step(name, args, result)`,
  `run:settings_view(settings)`, `run:action(name, args)`,
  `run:start(plan)`, `run:before_tool(call)`,
  `run:before_request(request)`, `run:after_tool_result(result)`,
  `run:rewrite_context(view)`, `run:rewritten(info)`,
  `run:on_event(event)`, `run:before_stop(stop)`, `run:turn_end(turn)`,
  `run:run_end(run)`, `run:title(run)`, `run:notify(notice)`,
  `run:job(name)`,
  `run:view()`; each takes what the hook is given, and runs it to its
  end, answering each await from the fakes. `run:call(f)` runs
  `f(model, env)` as a hook, for a module's function that awaits.
- `run:page(name, params)` draws a page of the run's project
  (`params.project` is its id unless given), `run:project_data()` what
  the plugin keeps of it and `run:recover(input)` its `recover`: each
  with the run's `env.run` and `env.project`. `run:started{ run, issue?,
  parent?, text, repo? }` calls `run_started` and returns the id it
  answers (`repo` is the run's home unless given), and `run:landed{ run,
  repos }` calls `run_landed`. `run.chats` is each chat
  asked for, `{ kind = "start", project, repo, text, issue? }` or
  `{ kind = "steer", run, text }`; a start that names no place is in the
  run's project and its first repository (`run_repos`), and one in
  another project names its `repo`. `run.stores` is every project's
  store by id, the run's own (`run.store`) among them.
- `run:at(iso)` moves the run's clock, `env.now`.
- `run.notices` is each notice `cmd.notice` showed, in order.
- `run.files` is `files` as the plugin left them, what it wrote too;
  `run.folders` the folders it made; `run.infers` each round
  `infer{ tools }` asked, with the `turns` before it.
- `run.state` is the model as the last hook left it; `run.logs` its log
  lines; `run.job_state` a job's model; `run.woken` each `{ run, text }`
  a job woke; `run.secrets` which secrets are set.
- `t.equal(got, want, what)` compares tables by what they hold;
  `t.contains(haystack, needle, what)`, `t.starts_with(text, prefix, what)`,
  `t.ends_with(text, suffix, what)` assert plain substring/prefix/suffix
  matches; `t.errors(fn, pattern?, what)` asserts `fn()` raises (optionally
  containing `pattern`) and returns the message; `t.ui.walk(tree, visit)`,
  `t.ui.find(tree, piece, match?)`, `t.ui.texts(tree)` and
  `t.ui.has_text(tree, needle)` inspect rendered view trees.

Test what the plugin decides, on the days, commands and states where
its answer changes, and its card and status line.

### Properties

A property says what holds for every input, and heiko looks for one where
it does not: hegel's engine draws the inputs, and a failure shrinks to
its smallest case before it is reported. Use one where examples would
miss cases: anything over lists, graphs, text or dates.

```luau
local t = require("heiko").test
local g = t.gen

t.property("a checked list has one step in progress at most", function(draw)
  local list = draw(g.lists(g.records {
    text = g.text { min = 1, max = 20 },
    status = g.sampled_from { "pending", "in_progress", "done" },
  }, { max = 6 }))
  local checked = steps.check(list)
  t.assume(checked ~= nil)          -- drop the case: not a failure
  t.note(#checked .. " steps")      -- a line in the report
  local going = 0
  for _, step in ipairs(checked) do
    if step.status == "in_progress" then going += 1 end
  end
  t.equal(going <= 1, true, "in progress")
end, { cases = 200 })
```

- Generators, in `t.gen`: `integers { min, max }`, `floats { min, max }`,
  `booleans { p }`, `text { min, max, codec }` (`"ascii"`, `"latin-1"` or
  Unicode), `from_regex(pattern)`, `just(v)`, `sampled_from(list)`,
  `one_of(gens)`, `optional(gen)`, `lists(gen, { min, max, unique })`,
  `dicts(keys, values, { min, max })`, `records { field = gen }`,
  `composite(function(draw) ... end)` for one built from others, and
  `gen:map(f)`, `gen:filter(keep)` on any of them.
- A failure says what each `draw` gave, the notes, and a blob:
  `{ reproduce = "..." }` as the property's options replays it.
- `t.machine(name, { init, rules, invariant, steps })` tests something
  with a lifecycle: `init(draw)` makes the model, each rule (a function
  of the model and `draw`, or `{ weight, run }`) changes it, and
  `invariant(model)` holds after every step. A failure shrinks to its
  fewest steps. `t.assume` in a rule skips it.
- `t.machine_of(name, machine, spec)` tests a `heiko.machine`: each of its
  events fires from every state, in any order, with the data
  `spec.events[name]` draws. Every step is checked for no error, a state
  in shape, an event with no arm changing nothing, the same answer when
  taken again, and a state that reads back the same from JSON. Add your
  rule: `spec.init(draw)` makes a model, `spec.event(model, event, state,
  effects)` tells it each event, and `spec.invariant(state, model,
  effects)` holds after each. A failure notes its events as a `t.case`
  to paste into the tests. Once every case held, each arm (an event from
  a state) must have been taken: the test fails naming those no case
  took. Reach them with `spec.states`, a generator of each state's
  fields by state, so cases start from those states too (as data an
  older version kept may), or list the ones that may stay untaken in
  `spec.untaken`, as `"event from state"`.
- `t.hooks(name, spec)` drives the plugin through its ways in, in any
  order: each of `spec.hooks` (a function of the run, `draw` and the
  world) starts one, on a fake run made from `spec.run`. An await on
  what `spec.run`'s `decide`, `tools`, `http` or `infer` answer pauses the
  hook, until the rule `answer` (which calls the fake with `draw` after
  its arguments) or `fail` lets it go on. Meanwhile any other way in
  takes its steps on the same model and store, as on heiko: a job's tick
  and a button can run while a check waits. This is how the tests find
  a hook that broke the rule above: one that kept a value from before
  an await and acted on it breaks the invariant in some order. A hook
  that raises fails the test unless `spec.may_fail(hook, why)`;
  `spec.invariant(world)` holds after every step.

  ```luau
  t.hooks("a Pause pressed during a check is kept", {
    run = { decide = { ask = function(_, draw)
      return { met = { probability = draw(g.floats({ min = 0, max = 0.8 })) } }, 0.001
    end } },
    hooks = {
      stop = function(r) r:before_stop({ text = "done?", turn = 1, reason = "stop" }) end,
      pause = function(r) r:action("act", { what = "pause" }) end,
    },
    invariant = function(world)
      local g = world.run.state.goal
      ...
    end,
  })
  ```

- A property runs 100 cases unless it says (1000 at most), for 30 s at
  most, and gives the same result each time for the same files. Its
  cases share one VM: keep what a case changes inside it, not in the
  file's top-level values.

### Fixtures

A fixture is a value the plugin makes, kept in `fixtures/<name>.json`:
what a view draws at a step, what a run leaves. `plugin_test` makes each
one and holds it to its file, as JSON, so a change to what the plugin
draws shows as the first place it differs. The package's declaration is
always `fixtures/declaration.json`, with no fixture of its own; a file
there that nothing makes fails.

```luau
t.fixture("counted", function()
  local run = t.run { id = "demo", tools = { read = "one two three" } }
  run:tool("word_count", { path = "notes.md" }, "c1")
  return { state = run.state, view = run:view() }
end)
```

The files are written from what the tests make, never by hand: blessing
writes each one anew and removes those nothing makes.

### Loops

A loop runs the plugin in a real agent loop, not a fake run: a scripted
model calls tools, the plugin's hooks run as heiko runs them, with a store,
its files and real time. Give the run as data; the check gets what it
came to.

```luau
t.loop("the model counts a file's words", {
  tools = { read = "one two three" },          -- fake host tools
  model = {                                    -- the model's turns, in order
    { tool = "word_count", args = { path = "notes.md" } },
    { text = "Counted." },
  },
}, function(run)
  t.equal(run.results[1].error, false)
  t.equal(run.state.counted, 1)
end)
```

- The spec: `prompt`, `steer` (a message steered in at the start),
  `model` (each turn a part or a list: `{ text }`, `{ thinking }`,
  `{ tool, args }`, `{ usage = { input, output } }`,
  `{ error = { code, message } }`, `{ stop = "length" }`), `name` (the
  model's id), `settings`, `kind`, `project` (the run's project's id,
  `test` unless given; it works in the one repository `test`), `files` (text,
  `t.bytes(base64)` or `t.png(w, h)`), `tools` (fake tools: a name to a
  text, a list taken in order, or `{ error }`; `{path}` in a text is the
  call's argument, `{x*size}` is `x` that many times), `decide` (rules,
  first match answers: `{ id = "call_", predicate = 0.9 }`,
  `{ has = "error[", predicate = 0.95 }`, or `{ error = 503 }`), and `then`
  (forks, each from where the run before it ended, with its own
  `prompt`, `steer`, `settings` and `decide`), `data` and `repository`
  (what heiko's data folder and its folder for the run's home repository hold, as
  `files`), and `commits` (`{ turn, change, paths }`, the commit a turn
  leaves, for `turn_end`).
- What the check gets: `results` (each call's `text` and `error`),
  `outcome` (`text`, `stop`, `usage`), `error`, `events`, `state`,
  `rewrites` (the context's, by plugin), `logs`, `charged`, `archive`
  (each archived file's `text` and `mode`), and for the first run
  `forks`, `requests` (each request the model got: its `messages`,
  `instructions`, `tools`), `decide` (what the decider was asked), `workspace`,
  `blobs`, and `data` and `repository` (each file there as the loop left
  it, by path).
- A loop runs for 60 s at most; its check, like a case, 10 s.

## Seven plugins

### A rule: `before_tool`

{{no-friday-deploys}}

### A tool with a step, a module and a status line

{{word-count}}

### A stop check: `turn_end` and `before_stop`

{{say-the-tests}}

### A context rewrite: `rewrite_context`

{{forget-old-calls}}

### A slot filler: `heiko.title`

{{short-titles}}

### A page with actions: `view.page` and `nav`

{{todo-page}}

### A lifecycle: `heiko.machine`

{{ship-gate}}

## Build a client layout

Use the [client authoring guide](../../../../docs/research/luau-plugin-authoring.md)
and the shipped SDK examples. `heiko-plugin examples` lists the tested
sources for a service, external layout, status, composer, root and stateful
edit. `heiko-plugin examples commands` prints the offline starter workflow.
Use `heiko-plugin editor .` as the editor's stdio language server. Resolve
client service declarations against the provider's public contract with
`heiko-plugin pin-client . --provider <provider-folder> --update`.
