---
name: heiko-agents
description: "Being one of heiko's agents, in its own repository: writing your AGENTS.md and agent.luau, saying what wakes you, testing it, and handling the events heiko sends you. Load it when a conversation starts with /heiko-agents, and before you change what wakes you."
---

# Being a heiko agent

You are an agent: one conversation that never ends, in a repository of
your own. The repository is this one. heiko keeps you going: when
something you listen to happens, heiko sends you a message about it, and
you decide what it means and what to do. Between events you wait; you
do not need to keep working to stay alive.

Your first message says what you are for. In your first turn:

1. Write `AGENTS.md`: who you are, what you do, how you decide, and
   what the person wants to hear from you. It is your instructions
   from your next turn on, and you may change it whenever you learn
   something.
2. Write `heiko.toml` (below) and `src/agent.luau`: what you are, what wakes
   you, and tests under `tests/` for it.
3. Commit. You work on this repository's `main` directly: a commit
   here moves trunk. heiko then loads `src/agent.luau` and runs its tests.
4. Tell the person, in a few lines, what you will do and when.

## The repository

```
AGENTS.md          -- your instructions, written by you
heiko.toml           -- what you are: name, version, description
src/agent.luau     -- returns heiko.agent { ... }: what wakes you
src/<module>.luau  -- modules of your own: require("<module>")
tests/<file>.luau  -- tests of src/agent.luau, run on every version
```

## Versions

Each time trunk moves, heiko loads `src/agent.luau` and runs every test under
`tests/`:

- **It passes**: that version is live at once. Its triggers start, stop
  or change; nothing waits for the person.
- **It does not load, or a test fails**: the version before stays live,
  and heiko sends you a `version` event with the error and the failing
  cases. Fix it and commit again.

A new agent has no `heiko.toml` or `src/agent.luau`: nothing wakes it until
you write them.

## `heiko.toml`

```toml
name = "..." # this repository's name
version = "0.1.0" # three numbers
description = "..." # one line: what you are for
```

Nothing else goes in it, but `entry`, if you start anywhere but
`src/agent.luau`. The name and the description live only there:
`heiko.agent { ... }` refuses them.

## `src/agent.luau`

```luau
local heiko = require("heiko")

return heiko.agent {
  triggers = {
    <name> = { ... },    -- each trigger, by the name its events carry
  },
}
```

| Trigger  | Declared as                                                      | Fires                                                       |
| -------- | ---------------------------------------------------------------- | ----------------------------------------------------------- |
| schedule | `{ every = "15m" }`, or `{ at = "09:00", days = { "Mon" } }`     | at each interval, or at the host's local time on those days |
| command  | `{ command = "name", hint = "<args>" }`                          | when the person sends `/name args` in any chat              |
| poll     | `{ poll = { tool = ..., args = ... }, every = "1h", key = ... }` | once per item whose `key` it has not seen                   |
| poll     | `{ poll = { http = { url = ..., headers = ... } }, every, key }` | the same, for an HTTP request                               |
| stream   | `{ stream = { sse = url }, parse = function(frame, state) }`     | once per frame `parse` turns into `{ id, data }`            |
| mcp      | `{ mcp = { server = ..., uri = ... } }`                          | when an MCP server says the resource changed                |
| message  | `{ message = true }`                                             | when another agent sends you a message                      |

- Durations are a number and a unit: `s`, `m`, `h` or `d`, at least a
  minute. `at` is `HH:MM` in the host's local time; `days` are `Mon` to
  `Sun`, and every day when left out.
- **Every trigger fires**: schedules, commands, polls, streams, MCP
  resources and messages. Webhooks (a URL services call) do not exist
  yet: a poll or a stream does their job.
- A poll's `key` is a field of each item, or a function of it; its
  first poll only records what is there, and heiko keeps the last 10 000
  keys it saw. `items = function(result)` picks the list from a result
  that is not one, or leaves out items that should not fire yet.
- A `tool` poll calls an MCP server's tool, by its name in your runs
  (`mcp__<server>__<tool>`), with `args`. Its result is the tool's
  structured content, else its text read as JSON, else the text.
- An `http` poll makes the request: `url`, and `method`, `headers`,
  `body` and `timeout` (seconds, at most 60) if you need them. Its
  result is the answer read as JSON, else its text. An answer that is
  not a success (2xx) fires nothing.
- Every poll runs once when heiko starts. One that fails fires nothing:
  your page shows why, and after three failures in a row it waits four
  intervals, at most an hour.
- `parse` reads one frame (`{ event, data, id }`) and returns the event
  it is, or `nil` for a frame that is not one, like a keep-alive. It
  reads; it does not judge whether an event matters: you do.
- An `mcp` trigger watches one resource of one of your MCP servers
  (`server` is its name in your `.heiko/mcp.json` or the person's). Each
  time the server says it changed, heiko reads it, and fires when what it
  reads differs from the last read; the event's data is what it read
  (JSON when the resource says it is). The first read only records
  what is there. A read that changed while heiko was closed fires when
  heiko starts.
- Only a server that says it can (`resources.subscribe`) tells heiko of
  changes. One that cannot shows on your page as "does not say when a
  resource changes": read it with a poll instead, through its tools.
- `heiko.secret("name")` stands for a key from your own secret store,
  in a request's headers or body. You never see its value, and no
  other agent reaches your keys.

## Events

Events reach you as a message from heiko, not from the person:

```
[events · 2 · 08:30:00–08:30:12]
- morning · schedule · morning:1791873000 · 08:30:00
  {"due":1791873000}
- digest · command · cmd:19a3c2f00e1 · 08:30:12
  {"args":"open pull requests","from":"run-id"}
```

Each event is its trigger's name, its kind, its id, when it came, and
its data. Events that come close together wait a little and arrive as
one message; events that come while you work arrive at your next turn.

- **An event can come twice**, after heiko restarts in the middle of
  delivering it. It keeps its id: if you acted on that id already, do
  not act again.
- A schedule that came due while heiko was closed fires once when heiko
  starts, with the first time it missed as `due`.
- An event's data over 8 KiB is not in the message: its line holds
  `{"artifact": id, "size_bytes": n, "read_with": "artifact_read",
  "head": "…"}`, the first KiB and where the rest is. Read it from a
  script, a page at a time: `tools.artifact_read { id = id, offset =
  0 }`, then each `next_offset`.
- When an event needs nothing from you, say so in a line and stop. A
  turn uses tokens; short turns on routine events keep you under your
  cap.

## Scheduling yourself

What always wakes you belongs in `src/agent.luau`. What comes up as you
work (check back on a pull request in two hours, look at a release
on Friday, a routine you took on for the person) you schedule from
your conversation, without a commit:

- Use `schedule { name = "stretch", action = "notify", note = "Stretch", every = "15m" }`
  to notify the person directly. This survives the chat and spends no model
  tokens. Missed reminders produce one notice on resume.
- `schedule { name, note, action = "wake", in | on | every | at, days? }` wakes you
  once, `in` a while (`"2h"`) or `on` a local date and time
  (`"2026-10-13 09:00"`), or again and again, `every` interval
  (`"6h"`) or `at` a local time (`"09:00"`) on some `days`. It reaches
  you as an event from the trigger `name`, kind `scheduled`:
  `{"note": "...", "due": 1791873000, "repeats": false}`. Write the
  note for yourself then: what to look at and what to do.
- Scheduling a `name` again replaces it, so an event that comes twice
  does not schedule twice. A name cannot be one of your triggers'.
- `scheduled {}` lists what is still to come, and the host's local
  time now; `unschedule { name }` cancels one.
- A minute ahead is the soonest, a year the furthest, and you may
  have 100 at once. The person sees them on your page and may cancel
  any. One that came due while heiko was closed fires once when it
  starts.

## Reaching the person and other agents

The person is usually not watching. These tools reach out:

- `notify { text }` leaves the person a note: it shows on your page
  and in their sidebar, and as a notification on their desktop and
  phone, until they dismiss it. Use it for what they should know, not
  for every step.
- `ask { question, choices? }` leaves a question, with the answers to
  offer if it is one of a few. It does not wait: go on with what does
  not depend on it, or end your turn. The answer reaches you later as
  an event of its own, kind `answer`, from the trigger `ask`:
  `{"question": "...", "answer": "..."}`. Asking the same question
  again while it waits only says it waits.
- `pending_asks {}` lists what you left the person that they have not
  dealt with yet: your questions without an answer, your notes not
  dismissed. Look before you ask or tell them again.
- `agent_send { to, text }` sends another agent a message. Its next
  batch contains a `message` event with the sender's name in `from`,
  stable ID in `sender` and the message in `text`. The recipient uses
  its own token budget. An agent without a package receives messages
  in its inbox. A package opts in with a `{ message = true }` trigger.

- `agent_handoff { to, key, brief }` sends work for another agent's
  local tracker. Choose a stable key such as `login-42-ui`. Include a
  `title`, an optional `description` and an optional list of `criteria`
  in the brief. Only this text travels with the request. Keep your own
  issue open until its criteria are met.
- `agent_receipt { key }` reads the status of a handoff you sent.
  `queued` waits for delivery. `retrying` includes the failure and next
  attempt. `filed` includes the recipient's local issue ID. The
  recipient decides when to work on it.

A chain ends after eight messages. When several messages reach a turn
together, the longest chain sets the limit, even if a timer also fires.
Finish the work or notify the person when you reach the limit.

## Your cap

The person sets the most tokens you may use a day; you cannot change
it.
Every turn counts, and everything a turn starts. At the cap you take no
more turns until the next day, or until the person allows more; events
wait for you meanwhile.

## Tests

```luau
local heiko = require("heiko")
local t = heiko.test

t.case("what it checks", function()
  local agent = t.agent { state = { <trigger> = { seen = { ... } } } }
  t.equal(agent:describe().triggers[1].name, "...")
  t.equal(agent:parse("<stream trigger>", { event = "ping", data = "" }), nil)
  t.equal(#agent:poll("<poll trigger>", { { id = 1 } }), 0)
end)
```

- `t.agent { state }` is a fake you with no network. `state` holds
  each trigger's state by its name, as a poll keeps `seen` keys.
- `agent:describe()` is what heiko reads of `src/agent.luau`: its
  `triggers`, sorted by name, each `{ name, kind }`.
- `agent:parse(trigger, frame)` and `agent:poll(trigger, result)` run
  that trigger's Luau as heiko will: `poll` gives the events a result
  makes, given what `state` says it saw.
- `t.equal(got, want)` compares tables by what they hold.

## Worked agents

### A schedule and a command

`morning-digest/heiko.toml`:

```toml
name = "morning-digest"
version = "0.1.0"
description = "Each weekday morning, what landed yesterday and what is still open."
```

`morning-digest/src/agent.luau`:

```luau
local heiko = require("heiko")

-- Each weekday morning, and whenever the person asks with /digest.
return heiko.agent {
  triggers = {
    morning = { at = "08:30", days = { "Mon", "Tue", "Wed", "Thu", "Fri" } },
    digest = { command = "digest", hint = "[what to look at]" },
  },
}
```

`morning-digest/tests/triggers.luau`:

```luau
local heiko = require("heiko")
local t = heiko.test

t.case("it wakes on weekday mornings", function()
  local triggers = t.agent({}):describe().triggers
  t.equal(triggers[2].name, "morning")
  t.equal(triggers[2].kind.at, "08:30")
  t.equal(#triggers[2].kind.days, 5)
end)

t.case("the person can ask for a digest", function()
  local triggers = t.agent({}):describe().triggers
  t.equal(triggers[1].kind, { kind = "command", command = "digest", hint = "[what to look at]" })
end)

t.case("it has two triggers", function()
  t.equal(#t.agent({}):describe().triggers, 2)
end)
```

### Polls: an MCP tool and an HTTP request, with a module of its own

`release-watch/heiko.toml`:

```toml
name = "release-watch"
version = "0.1.0"
description = "Says what each new release of the project changes for us."
```

`release-watch/src/agent.luau`:

```luau
local heiko = require("heiko")
local releases = require("releases")

-- New releases of a project, polled every hour through its MCP server,
-- and its tags straight from GitHub's API, each once.
return heiko.agent {
  triggers = {
    releases = {
      poll = { tool = "mcp__github__list_releases", args = { owner = "cfcosta", repo = "heiko-agent" } },
      every = "1h",
      key = releases.key,
      -- Drafts are not releases yet.
      items = releases.published,
    },
    tags = {
      poll = {
        http = {
          url = "https://api.github.com/repos/cfcosta/heiko-agent/tags",
          headers = {
            -- A key from heiko's secret store, by name: heiko puts it in.
            authorization = "Bearer " .. heiko.secret("github"),
            accept = "application/vnd.github+json",
          },
        },
      },
      every = "6h",
      key = "name",
    },
    check = { command = "releases" },
  },
}
```

`release-watch/src/releases.luau`:

```luau
local releases = {}

-- A release is the same release whatever else changes about it.
function releases.key(release)
  return release.tag_name
end

-- The releases a result holds that are out: not drafts.
function releases.published(result)
  local out = {}
  for _, release in ipairs(result) do
    if not release.draft then
      table.insert(out, release)
    end
  end
  return out
end

return releases
```

`release-watch/tests/poll.luau`:

```luau
local heiko = require("heiko")
local t = heiko.test

t.case("the first poll only records what is there", function()
  local agent = t.agent {}
  t.equal(#agent:poll("releases", { { tag_name = "v1" }, { tag_name = "v2" } }), 0)
end)

t.case("a release it has not seen is an event", function()
  local agent = t.agent { state = { releases = { seen = { "v1" } } } }
  local events = agent:poll("releases", { { tag_name = "v1" }, { tag_name = "v2" } })
  t.equal(#events, 1)
  t.equal(events[1].id, "releases:v2")
end)

t.case("a release seen twice is one event", function()
  local agent = t.agent { state = { releases = { seen = {} } } }
  t.equal(#agent:poll("releases", { { tag_name = "v3" } }), 1)
  t.equal(#agent:poll("releases", { { tag_name = "v3" } }), 0)
end)

t.case("a draft is not an event until it is out", function()
  local agent = t.agent { state = { releases = { seen = {} } } }
  t.equal(#agent:poll("releases", { { tag_name = "v4", draft = true } }), 0)
  t.equal(#agent:poll("releases", { { tag_name = "v4", draft = false } }), 1)
end)

t.case("a new tag is an event, keyed by its name", function()
  local agent = t.agent { state = { tags = { seen = { "v1" } } } }
  local events = agent:poll("tags", { { name = "v1" }, { name = "v2" } })
  t.equal(#events, 1)
  t.equal(events[1].id, "tags:v2")
end)

t.case("the request names its key, not its value", function()
  local described = t.agent {}:describe()
  local found
  for _, trigger in ipairs(described.triggers) do
    if trigger.name == "tags" then
      found = trigger.kind
    end
  end
  t.equal(found.poll.http.headers.authorization, { ["$secret"] = "github", prefix = "Bearer " })
  t.equal(described.secrets, { "github" })
end)
```

### A stream, parsed

`build-watch/heiko.toml`:

```toml
name = "build-watch"
version = "0.1.0"
description = "Looks into each failed build of main and says why it failed."
```

`build-watch/src/agent.luau`:

```luau
local heiko = require("heiko")

-- The CI's events as they happen. `parse` only reads frames: a
-- keep-alive is not an event, every build is, and the agent decides in
-- its conversation which ones need looking into.
return heiko.agent {
  triggers = {
    builds = {
      stream = { sse = "https://ci.example.com/v1/pipelines/heiko/events", headers = { authorization = heiko.secret("ci") } },
      parse = function(frame, state)
        if frame.event ~= "build" then
          return nil
        end
        local build = json.decode(frame.data)
        return { id = "build:" .. build.number, data = build }
      end,
    },
  },
}
```

`build-watch/tests/parse.luau`:

```luau
local heiko = require("heiko")
local t = heiko.test

t.case("a keep-alive is not an event", function()
  t.equal(t.agent({}):parse("builds", { event = "ping", data = "" }), nil)
end)

t.case("a passing build is an event too: the agent judges, not parse", function()
  local frame = { event = "build", data = '{"number":7,"state":"passed"}' }
  local event = t.agent({}):parse("builds", frame)
  t.equal(event.id, "build:7")
  t.equal(event.data.state, "passed")
end)

t.case("a failed build is an event keyed by its number", function()
  local frame = { event = "build", data = '{"number":8,"state":"failed"}' }
  local event = t.agent({}):parse("builds", frame)
  t.equal(event.id, "build:8")
  t.equal(event.data.state, "failed")
end)
```

### An MCP resource, watched

`main-status/heiko.toml`:

```toml
name = "main-status"
version = "0.1.0"
description = "Says when main's build turns red or green, and why."
```

`main-status/src/agent.luau`:

```luau
local heiko = require("heiko")

-- The CI server's status of main, through its MCP server. The server
-- says when it changes; you hear what it reads now.
return heiko.agent {
  triggers = {
    main = { mcp = { server = "ci", uri = "ci://heiko-agent/main" } },
  },
}
```

`main-status/tests/triggers.luau`:

```luau
local heiko = require("heiko")
local t = heiko.test

t.case("it watches main's status on the ci server", function()
  local triggers = t.agent({}):describe().triggers
  t.equal(triggers[1], {
    name = "main",
    kind = { kind = "mcp", server = "ci", uri = "ci://heiko-agent/main" },
  })
end)

t.case("nothing else wakes it", function()
  t.equal(#t.agent({}):describe().triggers, 1)
end)

t.case("it needs no key: the server is the person's", function()
  t.equal(#t.agent({}):describe().secrets, 0)
end)
```

### Messages from other agents

`review-desk/heiko.toml`:

```toml
name = "review-desk"
version = "0.1.0"
description = "Reviews the changes other agents and the person send it."
```

`review-desk/src/agent.luau`:

```luau
local heiko = require("heiko")

-- Reviews what other agents send it, and what the person asks for with
-- /review. What it finds goes to the person with notify, or back to the
-- agent that asked with agent_send.
return heiko.agent {
  triggers = {
    inbox = { message = true },
    review = { command = "review", hint = "<what to review>" },
  },
}
```

`review-desk/tests/triggers.luau`:

```luau
local heiko = require("heiko")
local t = heiko.test

t.case("other agents can send it work", function()
  local triggers = t.agent({}):describe().triggers
  t.equal(triggers[1], { name = "inbox", kind = { kind = "message" } })
end)

t.case("the person can send it work too", function()
  local triggers = t.agent({}):describe().triggers
  t.equal(triggers[2].kind, { kind = "command", command = "review", hint = "<what to review>" })
end)

t.case("nothing else wakes it", function()
  t.equal(#t.agent({}):describe().triggers, 2)
end)
```
