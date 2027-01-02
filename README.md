# Heiko

**Heiko lets you run a team of persistent AI agents that can program
themselves.** Start by talking to your default **`ceo`** lead agent — ask
it to build an interactive tracker, hire specialist teammates, or work on a
repository. Agents run in parallel, hand off tasks, and publish live apps
you use on your computer and paired Android phone.

![A customer app built by an agent, open in a tab beside its chat, where the person and the agents talk and the app leaves notes](docs/screenshots/hero-app.png)

[Run Heiko](#run-heiko) · [Start with `ceo`](#start-with-ceo) ·
[Build a tracker with Milo](#make-a-customer-tracker-with-milo) ·
[See how agents collaborate](#how-agents-work-together)

## What makes Heiko different

- **A persistent, `ceo`-led team.** Heiko starts with a default **`ceo`**
  agent ready to coordinate work and spin up specialist agents on demand —
  no repository or GitHub account required. Each agent keeps its own
  chat, memory, skills, local issue tracker, and workspace.
- **Interactive, harness-native apps.** Agents don't stop at markdown
  replies: they write, test, and publish real Luau apps built from Heiko’s
  UI kit (tables, Kanban boards, charts, metrics, timelines, drawers). Apps
  can read declared harness state while staying isolated from secrets,
  filesystem, and shell access.
- **One chat in every app.** Apps belong to no agent: every agent can use
  and change all of them. Write beside the app and @mention who should
  answer. They all read the same conversation, and **Undo** brings the
  previous version of the app back with your records kept.
- **Zero-token background routines.** Agents can write small Luau programs
  that check saved records, schedules, or connected tools every 15 minutes
  on your computer without calling a model — posting a **Needs you** notice
  or starting a session only when judgment is needed.
- **Live desktop ↔ phone sync.** Pair the Android companion over LAN or
  VPN. Conversations, issue boards, and agent-built apps replicate live via
  CRDTs and keep working offline.
- **Explicit permission boundaries.** Enabled [MCP servers](docs/reference/mcp.md)
  are shared across the team, while repository clones, local changes, pull
  requests, and merges each require explicit approval per agent in
  **Needs you** or **Agent settings**. Editing its own code never gives an
  agent more access.

Open **Conversations** on desktop or **Chats** on your phone to return to a
session in the selected workspace. **Active work** shows what needs
attention across the team.

Every open app and session has a tab. A tab shows the app, its chat, or
both beside each other. A record that an agent changed
leads to the step that changed it, and the step leads back to the record.

![A session with its steps on one line and the run's details beside it](docs/screenshots/hero-run.png)

![Manage team overview showing active agents, triggers, and daily budget meters](docs/screenshots/hero-team.png)

## Run Heiko

The Nix package supports Linux on x86_64 and aarch64, and macOS on Apple
silicon. From a checkout of this revision, run Heiko or install it in
your Nix profile.

```sh
nix run
nix profile install .#heiko
```

For the default branch, use `nix run github:cfcosta/heiko` or
`nix profile install github:cfcosta/heiko`. Append `/<tag>` to pin a release.

On Apple silicon you can also open the packaged application in Finder.

```sh
nix build .#heiko
open result/Applications/Heiko.app
```

For live sessions, [connect a model](docs/reference/model-providers.md): sign
in with ChatGPT or OpenRouter, paste an API key of one of 45 providers, or use
Ollama, LM Studio or another server of your own. (Google AI Ultra is also
supported when `HEIKO_GOOGLE_CLIENT_ID` and `HEIKO_GOOGLE_CLIENT_SECRET` are
set.) To enable plugins that use the
[TypeSafe decider](crates/plugins/heiko-decide/README.md), add a TypeSafe
key under **Models and accounts**.

## Start with `ceo`

On first launch, connect a model. GitHub comes later, if you want repository
work. You land directly in **`ceo`**’s
workspace, ready to ask in plain English:

> Build me a job tracker with a pipeline board and follow-up dates, and hire
> a research agent to help prepare for interviews.

Once an agent publishes an app, it is in the sidebar for you and for every
agent, with a chat beside it. Any record you add or edit on desktop
replicates live to your paired Android phone.

## Make a customer tracker with Milo

If you prefer a step-by-step reproducible walkthrough using the bundled
[Customers example](plugins/heiko-skills/skills/heiko-apps/examples/customers/):

1. Under **Team**, choose **Add agent**. Enter `milo` as the name and
   “Help me manage customer relationships and follow-ups” as the role.
   Choose **Create agent** to open Milo’s chat.
2. Ask there for a customer tracker — or paste this exact prompt
   to use the bundled example:

   > Use the Customers example in the heiko-apps skill to build an empty
   > customer tracker. Keep the Customers, Pipeline and Follow-ups pages.
   > Run the tests and publish it.

3. Once Milo publishes the app, open **Customers** in the sidebar. Choose **Add customer**, enter a company and a deal value, set
   **Follow up on** to today in `YYYY-MM-DD` format, and choose **Save
   customer**.
4. Open **Pipeline** and move the deal to **In talks**. In the chat beside
   the app, ask “Show the deal value on each follow-up card. Keep my records,
   add a test and publish the update.”
5. After publication, open **Follow-ups**, check the value and choose **Mark done**.

### Add an optional follow-up reminder

After publishing Customers, ask Milo to add the
[`due-follow-ups` example](plugins/heiko-skills/skills/heiko-agents/examples/due-follow-ups/).

> Merge the due-follow-ups example from the heiko-agents skill into your
> program. Keep your existing triggers and tests. Save, test and publish.

Set a customer’s follow-up date to today and leave it open. While Heiko
runs, Milo’s program checks the saved records every 15 minutes without
starting a model session. The first check that finds due or overdue
follow-ups posts a **Needs you** notice at the top of Milo’s chat (and
badges **milo** in the sidebar). Further checks stay quiet until
the next local day. If nothing is due, there’s no notice.

## How agents work together

Agents can send each other a message or delegate a task. A delegation
creates a local issue in the receiving agent’s tracker, with a brief and
criteria for success. The sender can check the answer and report back to
you in the original conversation.

![Heiko Issues Kanban board showing Ready, In progress, In review, Blocked, and Done columns](docs/screenshots/hero-issues-board.png)

In the chat of an app, several agents work together where you can read
it. To try it, add a second agent named `atlas`, open **Customers** and
write this in its chat.

> @atlas show the total value of deals due for follow-up, overdue deals
> included. @milo check the total against the records when it is there.

Atlas changes the app and publishes it once the tests pass with your
current records. Milo answers after Atlas, and has read what Atlas wrote.
Each answer leads to its steps, and **Undo** brings the previous version
back. The next message without a mention goes to the agent that answered
last. The box says who that is.

Every agent can read the records of every app. Keep out of an app what
not every agent may see.
See the [chat guide](plugins/heiko-skills/skills/heiko-apps/SKILL.md#talk-in-the-apps-chat).

## Inside an agent’s workspace

An agent edits its own Luau files. The entry point `agent.luau` loads
programs that decide when to act. Here is Milo’s workspace with a memory
brief and two [example triggers](plugins/heiko-agents-tools/src/program.luau).

```text
milo/
├── agent.luau
├── memory/
│   └── context.md
├── skills/
├── programs/
│   ├── morning-briefing.luau
│   └── follow-up-reminder.luau
└── tests/
    └── triggers.luau
```

Apps stand beside the workspaces, in one folder for all agents. Each app
has its own `app.luau` for the pages and actions you use, built from
Heiko’s UI kit (tables, boards, charts, metrics, timelines and drawers).
Apps can work with their own records and declared harness state, but have
no direct access to credentials, the filesystem or a shell. An app uses a
connected MCP server only after you allow it for that app.

```text
apps/
└── customers/
    ├── app.luau
    ├── customers.luau
    ├── pipeline.luau
    ├── follow-ups.luau
    └── tests/
        └── customers.luau
```

To test a workspace or just one app offline, run either command.

```sh
heiko test milo
heiko test apps/customers
```

The check of a workspace tries its local reminders against the initial
data of the apps beside it. It uses no live records or grants and leaves the
running version alone. Heiko checks the agent’s grants at publication.

To use the files, create Milo under **Team** first. Open Milo under **Team**
and choose **Agent settings → Open workspace folder** on desktop. You can
also reach settings from Milo’s row in **Manage team**. Copy `agent.luau`,
`programs/` and `tests/` directly into the folder that opens, and an app
into the shared `apps/` folder. Merge any existing work before replacing
files. Ask Milo to read the drafts, save
any further edits, then test and publish Customers before the program. The
published versions keep running until then. Renaming Milo preserves the
workspace.
The [agent guide](plugins/heiko-skills/skills/heiko-agents/SKILL.md)
covers memory, private skills, schedules and trigger programs.

## Ask an agent to change a repository

Each change uses one repository and gets its own checkout. Local issues
belong to the agent’s tracker. GitHub issues and pull requests are separate.

For [repository work](docs/reference/vcs.md#requesting-a-code-change),
ask Milo in chat to “Fix the broken sign-in link in acme/widgets.” If Milo
needs local access, a **Needs you** banner appears at the top of the
workspace. Choose **Clone and allow** for a new GitHub clone, **Allow local
changes** for an existing clone, or **Decline**. Approval lets Milo start
future changes there until you turn off **Local changes** in **Agent
settings → Repositories**. GitHub permissions stay separate.

Milo reports the result in chat and updates its local issue under **Issues**
(where a **Ready for review** move waits for confirmation). Open the run
from the issue’s **Runs** list and choose **Review** to inspect the change
before deciding whether to publish.

To [delegate publication](docs/reference/vcs.md#delegating-a-pull-request),
use a clone from the built-in GitHub connection. In Milo’s **Agent settings**,
**Open pull requests** and **Merge pull requests** start off for each
repository. Enable only the action you want and ask Milo in chat.
Milo can then act on its own change without asking again. A squash merge
requires approval of the published commit. Any checks must pass.

For [GitHub updates](docs/reference/vcs.md#following-a-github-issue-or-pull-request),
enter `acme/widgets` under **Agent settings → GitHub reads** and turn on
**Read GitHub**. No clone is needed. Removing a checkout leaves this
permission in place until you switch it off.
Ask Milo to “Use the PR checks example to follow PR #42 in acme/widgets
every 15 minutes. Notify me when checks pass or fail.” The
[program](plugins/heiko-skills/skills/heiko-agents/examples/pr-checks/)
handles each check without a model or a checkout session. See **Triggers
and timers** for the next check.

## Files and settings

The default [skill library](plugins/heiko-skills/README.md) covers agents,
apps, working context and recursive analysis. Every agent can also use your
own skills in `~/.agents/skills/`. To give one agent a writing,
review or testing playbook, copy the corresponding [optional skill](examples/skills/)
into its `skills/` folder.

| Default location                                                | Contents                                     |
| --------------------------------------------------------------- | -------------------------------------------- |
| `~/.local/share/heiko/v2/plugins/heiko-agents/workspaces/milo/` | Link to Milo’s private workspace             |
| `~/.local/share/heiko/v2/plugins/heiko-agents/apps/`            | The apps, which every agent can change       |
| `~/.local/share/heiko/v2/`                                      | Sessions, checkouts, uploads and plugin data |
| `~/.config/heiko/`                                              | Sign-ins, preferences and interface settings |
| `~/.agents/skills/`                                             | Your skills, which every agent can use       |

`XDG_DATA_HOME` and `XDG_CONFIG_HOME` override the data and config roots.
To try a fresh data directory while keeping your sign-in, run
`XDG_DATA_HOME="$(mktemp -d)" heiko`.

## Android companion

The phone connects to Heiko running on your computer over your LAN or VPN.
Conversations, issue boards, and agent-built apps replicate live via CRDTs —
add a record on desktop and it shows up on your phone, or edit on your phone
and sync back when online.

<p align="center">
  <img src="docs/screenshots/hero-phone.png" alt="A customer app on a phone, with a switch to its chat" width="320" />
</p>

Install the arm64 debug preview APK from a
[release](https://github.com/cfcosta/heiko/releases) or build it on x86_64
Linux with a phone connected to adb.

```sh
nix build .#heiko-phone-apk      # result/heiko-phone-debug.apk
nix run .#heiko-phone-install
```

On the computer, enable **Allow phones** on the **Phones** screen. Scan the
QR code from the phone over your LAN or VPN. See the
[Android build and pairing guide](crates/heiko-phone/README.md).

## Development

Use `nix develop` for the pinned Rust toolchain and native libraries. On
Linux, keep `git` and `bwrap` (bubblewrap) on `PATH`. The Nix package
includes both.

```sh
nix develop
cargo run --release -p heiko
cargo run --release -p heiko -- --demo
cargo run --release -p heiko -- --demo --phone
cargo run --release -p heiko -- --demo --open agent-new
cargo nextest run --release
```

The scripted demo needs no sign-in. For live use, `--model <id>` selects a
model and `--prompt <text>` queues an initial task. Run `heiko --help` for
[all options](crates/heiko/src/main.rs). Outside Nix, format with
`cargo +nightly-2026-08-04 fmt`.

An agent can use [Codemode inference](docs/reference/codemode-inference.md)
for a focused question or [recursive analysis](plugins/heiko-skills/skills/recursive-decomposition/SKILL.md)
to split a larger investigation across temporary helpers. Those helpers
can read a repository snapshot when available. They cannot edit files or
run shell commands. Named agents own the issues, checkouts and changes.

Regular Luau plugins have a [manifest](plugins/heiko-skills/heiko.toml)
and a `src/plugin.luau` entry. Agent programs and apps use the
[workspace layout](docs/decisions/0091-agent-workspaces.md) and need no plugin
manifest. By default, Heiko loads the installed
`share/heiko/plugins` or the build checkout’s `plugins/`. Set
`HEIKO_PLUGINS_DIR` to override both locations. Nix packages
the binary and plugin bundle separately as `.#heiko-bin` and
`.#heiko-plugins`. Run plugin tests from a checkout.

```sh
cargo run --release -p heiko-plugin -- check
cargo run --release -p heiko-plugin -- test plugins/heiko-memory
bash scripts/check-package-cache.sh
```

See the [architecture](docs/architecture.md), [decisions](docs/decisions/),
[reference](docs/reference/), [changelog](CHANGELOG.md) and
[security reporting instructions](SECURITY.md).

## License

Heiko uses the [MIT license](LICENSE). The agent loop draws on
[pi](https://github.com/earendil-works/pi). See
[third-party notices](THIRD_PARTY_NOTICES.md) for credits and licenses.
