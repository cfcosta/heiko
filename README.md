# heiko

heiko is a coding agent that runs on your Linux desktop and that you can
also steer from an Android phone. It works in your GitHub repositories,
grouped into projects: each run gets its own jj workspace with every
repository of its project, the model commits its own work, and that work
goes to GitHub as pull requests. It runs on your ChatGPT
plan through Sign in with ChatGPT, so there are no API keys and the
interface shows no dollar amounts.

The name is 並行 (heikō), "in parallel": several agents work side by
side.

![An issue in heiko, open on the run that works on it: its tool calls, and the issue's panel](docs/screenshots/issue.png)

## A tour

### Projects and the inbox

The switcher at the top of the sidebar picks a project. A project holds
its repositories (none, one or several), its issues, its runs, and one
constitution, memory and set of MCP servers that its repositories share.
Under the switcher are New run, Search, the inbox and the project's
runs, each with its status icon.

The app opens on the project's inbox: what waits on you, and nothing
else. A run that asks you something, one that stopped, one ready to
land, a move it proposes for its issue, changes not pushed, issues ready
to pick up, and what the constitution or an MCP server needs you to
decide. Each is answered in place, with what it is about beside the
list, and moves to Done.

<p>
  <img src="docs/screenshots/inbox.png" alt="The inbox: a run asks a question, answered in place" width="49%">
  <img src="docs/screenshots/inbox-land.png" alt="A run ready to land in two repositories, from the inbox" width="49%">
</p>

### Issues own the work

An issue is work that changes code. A run starts on an issue you pick,
or on none; while it only reads and investigates it has none, and when
its work turns to changing code its agent opens one, or joins one that
fits. The board has five columns, Ready, In progress, To land, Blocked
and Done, and the list shows the same issues grouped by column. A run
proposes every move of its issue in the inbox; it never moves a card by
itself.

<p>
  <img src="docs/screenshots/issues-board.png" alt="A project's issues on the board" width="49%">
  <img src="docs/screenshots/issues-list.png" alt="The same issues as a list" width="49%">
</p>

An issue opens on its runs as tabs, the newest open, with the issue's
column, priority, maker and repositories beside it. A new run reads as
one sentence whose words are what you can change: the issue, the model
and the effort. "Save for later" makes the issue and no run. A run with
no issue opens as its own page.

<p>
  <img src="docs/screenshots/new-run.png" alt="The new-run composer, and the issues ready to pick up" width="49%">
  <img src="docs/screenshots/run-investigating.png" alt="A run that only investigates, with no issue" width="49%">
</p>

In a run, what you wrote and what the model answered lead. A tool call
is one line on the turn's line: an icon, the tool's name, its subject and
its count. It opens to show matches by file, a diff, or output.

### Repositories, Workspace, and stacked diffs

The Repositories screen lists each repository's default branch and open runs,
while the project **Workspace** integrates all active runs into one working
tree where you can run tests, edit files, and route changes back to a run or
into a new run. Any run but a sub-agent can spawn up to 8 sub-agents to work
side by side, or be forked at a turn; its crew sits above the composer while
they work.

<p>
  <img src="docs/screenshots/repositories.png" alt="A project's repositories" width="49%">
  <img src="docs/screenshots/crew.png" alt="A run's crew: sub-agents at work above the composer" width="49%">
</p>

Each repository's local `main` stays a read-only mirror of
`origin/<default-branch>`. A finished fork lands on its parent across every
repository it touched (or in none), and while the parent is working, landings
wait in a queue; any conflict goes to the parent's next turn to resolve. A
top-level run ships by replaying its stack onto `origin/<default-branch>` and
opening pull requests on GitHub (or advancing a local `ship/<slug>` bookmark
for local-only folders).

<p>
  <img src="docs/screenshots/land.png" alt="A fork landing on its parent, with a conflict" width="49%">
  <img src="docs/screenshots/land-queue.png" alt="Two runs waiting to land on their parent" width="49%">
</p>

Forks of the same checkpoint can be compared side by side: turns, tokens,
tests and code. The model reaches version control only through its own
tools, whose calls you can open in the run.

<p>
  <img src="docs/screenshots/compare.png" alt="Two forks compared side by side" width="49%">
  <img src="docs/screenshots/vcs.png" alt="A finished run with its version-control calls" width="49%">
</p>

### GitHub

A run ships its work as a pull request per repository it changed, with
a description written from the run. heiko never pushes `main`: local
`main` follows GitHub's.

<p>
  <img src="docs/screenshots/pull-request.png" alt="Opening a pull request from a run" width="49%">
</p>

### Talking with the agent

The agent can ask you structured questions, with a preview for each
choice, in place of the composer. You can always write your own answer
instead.

![A question from the agent, with previews, in place of the composer](docs/screenshots/ask.png)

You can send it images: paste them, drop them on the composer, or
attach them.

![An image sent to the agent, and another waiting in the composer](docs/screenshots/uploads.png)

### Agents that keep going

An agent is a conversation that never ends, in a project of its own.
Schedules, polls and streams wake it, it keeps to a daily budget, and it
can rewrite its own `src/agent.luau` as it learns. It leaves you questions
and notes on the Agents page.

<p>
  <img src="docs/screenshots/agents.png" alt="The Agents page" width="49%">
  <img src="docs/screenshots/agent.png" alt="An agent's conversation, with what wakes it" width="49%">
</p>

A plain run can schedule itself to wake up once, later, with a note to
itself.

![A run that scheduled itself a look at a pull request](docs/screenshots/scheduled.png)

### On your phone

The phone runs no agent. It pairs with the heiko on your computer by QR
code, over your LAN or a VPN such as Tailscale, and shows and steers the
same projects in one column. A bar at the bottom has Inbox, Issues, Runs
and More; the inbox is the list alone and an item opens to its answer,
the board shows one column at a time, and an issue opens on its newest
run.

![The computer's Phones screen, with its pairing code](docs/screenshots/phones.png)

<p>
  <img src="docs/screenshots/phone-inbox.png" alt="The inbox on a phone" width="19%">
  <img src="docs/screenshots/phone-board.png" alt="The issues on a phone, one column at a time" width="19%">
  <img src="docs/screenshots/phone-issue.png" alt="An issue on a phone, open on its newest run" width="19%">
  <img src="docs/screenshots/phone-ask.png" alt="A question from the agent on a phone" width="19%">
  <img src="docs/screenshots/phone-pair.png" alt="Pairing a phone by QR code" width="19%">
</p>

### Plugins

Most of heiko is plugins. Each has a half every screen draws (the phone
links it) and a half on the computer that does the work, and each has
its settings in a pane on the Plugins page. You can write your own in
Luau: `/plugin` and what it should do, in any run. heiko keeps them in a
repository of its own, tests them, and loads each change once it lands.
A plugin's notes in a run are drawn with the interface's own pieces:
status icons, badges, pills, rows of bars, tables and boards.

<p>
  <img src="docs/screenshots/plugins.png" alt="The built-in plugins and their settings" width="49%">
  <img src="docs/screenshots/plugins-yours.png" alt="Your own plugins, one waiting for your approval" width="49%">
</p>

What the built-in plugins add:

- **Codemode.** A tool whose input is a Luau script that calls the
  run's other tools as functions, to chain calls, run them in parallel
  and filter large results before the model reads them. Its call is one
  row; open, it holds the calls it made.

  ![A codemode call, with each tool it called and its output](docs/screenshots/codemode.png)

- **Long-term memory.** A Zettelkasten of typed, linked Markdown notes,
  one store per project, that runs search and write. A run starts with
  the notes that fit its task. What Claude Code and Codex learned on this
  computer can come along: memory reads what they saved and their chats,
  and proposes notes you keep or drop.

  ![A project's memory notes](docs/screenshots/memory.png)

- **The constitution.** A project's rules. The decider checks every tool
  call and final answer against them; a call that breaks one is blocked
  and sent back to the model, and a held final answer waits in the
  inbox.

  ![A project's rules](docs/screenshots/constitution.png)

- **MCP.** Connects runs to MCP servers and adds their tools. A
  project's own servers wait for your approval in the inbox.

  ![A project's MCP servers](docs/screenshots/mcp.png)

- **Fast compaction.** Prunes large tool outputs and stale tool history
  with the decider, keeping what stays word for word, and shows what it dropped
  and why. Tree compaction and summarizing compaction take over when
  pruning is not enough.

  ![Fast compaction's ledger for a run](docs/screenshots/ledger.png)

- **direnv.** Runs the agent's commands in the repository's direnv
  environment, once you allow it.

  ![heiko asking whether to load a repository's .envrc](docs/screenshots/direnv.png)

- **Issues and todos.** `heiko-issues` keeps a project's issues, their
  runs, priorities and dependencies, and the moves runs propose;
  `heiko-todo` keeps a run's own working checklist above the composer.

  ![A run's working checklist above the composer](docs/screenshots/todo.png)

- **Skills.** Instructions from `~/.agents/skills`, which the model
  loads when a task calls for one.

  ![A skill the model loaded](docs/screenshots/skill.png)

- **`/goal`.** Keeps a run going until a condition holds, checked with
  the decider, within a budget you set.

  ![A goal on a run, not met yet](docs/screenshots/goal.png)

- **The watcher.** Off by default. Now and then, a short note on what
  you likely missed.

  ![The watcher's note on what changed](docs/screenshots/watcher.png)

- **Reasoning.** Picks each message's reasoning effort from its task,
  with the decider.

  ![The reasoning effort picked for a message, and the memory notes recalled for it](docs/screenshots/reasoning.png)

Several plugins ask the decider, TypeSafe's System One model, for small and
cheap decisions.

### Finding your way

History lists every run in every project, by day, and
search reaches any run, issue or action.

<p>
  <img src="docs/screenshots/history.png" alt="History" width="49%">
  <img src="docs/screenshots/search.png" alt="Search" width="49%">
</p>

## Requirements

- Linux, on x86_64 or aarch64. Building the phone app also needs
  x86_64.
- A ChatGPT plan that allows use through Sign in with ChatGPT.
- A GitHub account is optional: required for cloning from GitHub, syncing
  GitHub issues, and opening/merging pull requests. Existing local Git or
  Jujutsu folders work offline without GitHub and ship to local
  `ship/<slug>` bookmarks.
- For the plugins that ask the decider: `TYPESAFE_API_KEY` in the environment.
- `git` and `bwrap` (`bubblewrap`) on `PATH`, since pushes go through
  `git` and agent commands run in a `bwrap` sandbox. The Nix package
  brings both.

## Running it

With Nix (Linux desktop):

```sh
nix run github:cfcosta/heiko/v0.1.0               # run v0.1.0 directly
nix profile install github:cfcosta/heiko/v0.1.0   # or install to your profile
```

From a local checkout:

```sh
nix run                                           # the packaged app
cargo run --release -p heiko                      # the same, inside `nix develop`
```

heiko is not one file: it reads its Luau plugins at startup from
`share/heiko/plugins` beside the binary, or from `plugins/` in the checkout it
was built from, or from `HEIKO_PLUGINS_DIR` (ADR 0051). Without them it starts
no agents, and says why. `heiko-plugin test plugins/heiko-memory` runs one's tests
with nothing to compile, and `heiko-plugin check` loads them all (ADR 0053).

The Nix desktop package joins `.#heiko-bin` with `.#heiko-plugins`. The
plugin bundle is a filtered source tree with no nixpkgs or Rust dependency.
It ships the runtime files, demo fixtures, skills, and examples, but not the
checkout's plugin test suites. A bundled Luau edit updates the bundle and the
join without rebuilding Rust. Run `bash scripts/check-package-cache.sh` to
check these cache boundaries.

On first start, heiko asks you to sign in with ChatGPT and (optionally)
GitHub, then to make a project. A project needs no repository; "Add a
repository" on its Repositories screen picks one from GitHub to clone
into the selected project. On desktop, choose **Add local folder** on the
same screen to add an existing Git or Jujutsu checkout in place without
signing in to GitHub.

| Repository kind          | GitHub auth  | Setup effect                                                               | Working copies                                               | Shipping destination                                             |
| ------------------------ | ------------ | -------------------------------------------------------------------------- | ------------------------------------------------------------ | ---------------------------------------------------------------- |
| **No repositories**      | Optional     | None                                                                       | Plain run folder (no VCS tools)                              | N/A                                                              |
| **GitHub clone**         | Required     | Cloned under heiko's data dir with `main` read-only                        | Isolated per-run workspaces + combined project **Workspace** | Pull request on `heiko/<slug>` against `origin/<default-branch>` |
| **Local Git folder**     | Not required | Initializes colocated `.jj/` in place (leaves `.git/` and branches intact) | Isolated per-run workspaces + combined project **Workspace** | Local `ship/<slug>` bookmark (`main` stays read-only)            |
| **Local Jujutsu folder** | Not required | Reuses existing `.jj/` and tracks run heads under `refs/heiko/`            | Isolated per-run workspaces + combined project **Workspace** | Local `ship/<slug>` bookmark (`main` stays read-only)            |

<p>
  <img src="docs/screenshots/welcome.png" alt="The first screen of onboarding" width="49%">
  <img src="docs/screenshots/model.png" alt="Connecting heiko to ChatGPT" width="49%">
</p>

`--model <id>` picks the model (gpt-6.2-sol by default), and
`--prompt <text>` starts a run with that task. The demo replays a
scripted session with no sign-in and no agent:

```sh
cargo run --release -p heiko -- --demo
cargo run --release -p heiko -- --demo --phone         # the phone layout
cargo run --release -p heiko -- --demo --open skill    # one screen
```

[crates/heiko/README.md](crates/heiko/README.md) lists every flag. The
screenshots here come from the demo: `scripts/readme-screenshots.sh`
takes them again.

### On macOS (Apple silicon)

Build the Nix package and open its application in Finder:

```sh
nix build .#heiko
open result/Applications/Heiko.app
```

You can also open `Heiko.app` directly in Finder. The app uses the Nix
package's runtime dependencies and bundled plugins.

### On a phone (Android debug preview)

The Android companion is available as a sideloaded debug preview APK on
each GitHub Release (`heiko-<version>-android-arm64-debug-preview.apk`),
or built locally from a checkout on x86_64 Linux:

```sh
nix build .#heiko-phone-apk      # result/heiko-phone-debug.apk
nix run .#heiko-phone-install    # installs it on the phone adb sees
```

Preview APKs are signed with the repository's committed debug keystore so
sideloaded builds upgrade cleanly in place. Turn on "Allow phones" on the
computer's Phones screen, then scan the QR code it shows from the phone.
[crates/heiko-phone/README.md](crates/heiko-phone/README.md) has the
details, including how to build without Nix.

### Where heiko keeps things

| Path                         | What                                              |
| ---------------------------- | ------------------------------------------------- |
| `~/.local/share/heiko/repos` | The clones, with a jj workspace per run           |
| `~/.local/share/heiko/`      | The run store, uploads, and the plugins' own data |
| `~/.config/heiko/`           | Sign-ins, model choices and interface settings    |
| `~/.agents/skills`           | Your skills, shared with other agents             |

These follow `$XDG_DATA_HOME` and `$XDG_CONFIG_HOME` when they're set.
[crates/heiko-ui/README.md](crates/heiko-ui/README.md) has the full list.

If you start with an empty Heiko data directory and keep your existing
sign-in, Heiko opens **New project**. To try this without moving or
deleting your existing data, launch with a fresh data directory:

```sh
XDG_DATA_HOME="$(mktemp -d)" heiko
```

## Development

The workspace pins a stable toolchain and uses Rust edition 2024.
`nix develop` provides it, along with the native libraries Rune and the
terminal need. Its rustfmt comes from a pinned nightly, because
`rustfmt.toml` uses nightly-only import options; outside Nix, format with
`cargo +nightly-2026-08-04 fmt`.

```sh
nix develop
cargo run --release -p heiko
cargo nextest run --release    # the tests: no sign-in or network needed
```

The tests drive the real host and interface with scripted models and
fake OpenAI, ChatGPT and GitHub servers. The evaluations under
`crates/evals/` are separate, and most of them make real model calls.

### How it fits together

| Layer         | Crates                                                                                    |
| ------------- | ----------------------------------------------------------------------------------------- |
| The app       | `heiko` (desktop), `heiko-phone` (Android)                                                |
| The interface | `heiko-ui-remote` (every screen, shared by desktop and phone), `heiko-ui-kit` (the look)  |
| The host      | `heiko-ui`: runs agents, clones, lands, pushes, notifies, serves phones                   |
| Plugins       | `crates/plugins/`: `heiko-<name>` for what screens draw, `heiko-<name>-host` for the work |
| Plugin seams  | `heiko-ui-plugin`: `UiPlugin`, `HostHalf`, extension points                               |
| Phones        | `heiko-remote`: pairing, the TLS identity, the wire                                       |
| The agent     | `heiko-agent` (the loop, tools, plugins), `heiko-ai` (OpenAI over WebSocket)              |
| Storage       | `heiko-store`, `heiko-store-sqlite`, `heiko-artifacts`                                    |
| Support       | `heiko-terminal` (command output in a real terminal), `heiko-testing`                     |

Each crate has a README. [docs/architecture.md](docs/architecture.md)
covers how the crates connect, [docs/decisions/](docs/decisions/) records
why each fixed decision was made, and [docs/reference/](docs/reference/)
documents each part's exact behaviour.

The agent loop, its event model and tool validation are ported from
[pi](https://github.com/earendil-works/pi). The command tools follow
Codex's unified exec.

## Status

heiko `v0.1.0` targets Linux desktop, with the Android companion shipped
as a sideloaded debug preview. See [CHANGELOG.md](CHANGELOG.md) for what
is included and [SECURITY.md](SECURITY.md) for vulnerability reporting.

## License

heiko is under the [MIT license](LICENSE). Parts of it come from pi and
other projects, under their own licenses:
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) lists them.
