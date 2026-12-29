# Heiko

Heiko is a desktop app for working with a team of named agents. Give each
agent a purpose, message it when you need something, and come back to its
work later. A teammate can track local issues, run a weekday briefing or
build an app you use directly from the sidebar.

The desktop host opens sessions when messages, schedules or other configured
events arrive. Each agent keeps its own inbox, memory, skills and apps between
sessions. You choose which MCP servers, checkouts and GitHub repositories
each agent can use. Your personal workspace stays separate.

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

For live sessions, [sign in with ChatGPT](docs/reference/chatgpt-sign-in.md)
using a plan that supports it. GitHub is optional. You can use local issues
and build apps without connecting a repository. Plugins that use the
[TypeSafe decider](crates/plugins/heiko-decide/README.md) read
`TYPESAFE_API_KEY` from the environment.

## Make a customer tracker with Milo

1. Under **Team**, choose **Add agent**. Enter `milo` as the name and
   “Help me manage customer relationships and follow-ups” as the role.
   You can leave MCP servers unselected.
2. In Milo’s Inbox, send this message.

   > Use the Customers example in the heiko-apps skill to build an empty
   > customer tracker. Keep the Customers, Pipeline and Follow-ups pages.
   > Run the tests and publish it in your workspace.

3. Once Milo publishes the app, open **Customers** in Milo’s Inbox or sidebar.
   Choose **Add customer**, enter a company and a deal value, set **Follow up
   on** to today in `YYYY-MM-DD` format, and choose **Save customer**.
4. Open **Pipeline** and move the deal to **In talks**. In Milo’s Inbox,
   ask “Show the deal value on each follow-up card. Keep my records, add a
   test and publish the update.”
5. After publication, open **Follow-ups**, check the value and choose **Mark done**.

The [example source and tests](plugins/heiko-skills/skills/heiko-apps/examples/customers/)
show how the pages work. The [app guide](plugins/heiko-skills/skills/heiko-apps/SKILL.md)
covers editing, testing, CSV exports and sharing a change with a teammate.

### Add an optional Inbox reminder

After publishing Customers, ask Milo to add the
[`due-follow-ups` example](plugins/heiko-skills/skills/heiko-agents/examples/due-follow-ups/).

> Merge the due-follow-ups example from the heiko-agents skill into your
> program. Keep your existing triggers and tests. Save, test and publish.

Set a customer’s follow-up date to today and leave it open. While Heiko
runs, Milo’s program checks the saved records every 15 minutes without
starting a model session. The first check that finds due or overdue
follow-ups posts the count in Milo’s Inbox. Further checks stay quiet
until the next local day. If nothing is due, there’s no notice.

## Inside an agent’s workspace

A new agent starts with `agent.luau` and empty folders. Here is what Milo’s
workspace could look like after adding the tracker, private context and two
[example triggers](plugins/heiko-agents-tools/src/program.luau).

```text
milo/
├── agent.luau
├── memory/
│   └── context.md
├── skills/
├── programs/
│   ├── morning-briefing.luau
│   └── follow-up-reminder.luau
├── tests/
│   └── triggers.luau
└── apps/
    └── customers/
        ├── app.luau
        ├── customers.luau
        ├── pipeline.luau
        ├── follow-ups.luau
        └── tests/
            └── customers.luau
```

To test an extracted workspace or just one app offline, run either command
from the folder containing `milo/`.

```sh
heiko test milo
heiko test milo/apps/customers
```

The full check runs the app tests and tries any local reminders against
each app’s initial data. It uses no live records or grants and leaves the
running version alone. Heiko checks the agent’s grants at publication.

To use the files, create Milo under **Team** first. In Milo’s Inbox choose
**Agent settings → Open workspace folder** on desktop. You can also reach
settings from Milo’s row in **Manage team**. Copy `agent.luau`, `programs/`,
`tests/` and `apps/` directly into the folder that opens. Merge any existing
work before replacing files. Ask Milo to read the drafts, save any further
edits, then test and publish Customers before the program. The published
versions keep running until then. Renaming Milo preserves the workspace.
The [agent guide](plugins/heiko-skills/skills/heiko-agents/SKILL.md)
covers memory, private skills, schedules and trigger programs.

For [repository work](docs/reference/vcs.md#requesting-a-code-change),
send Milo’s Inbox a request like “Fix the broken sign-in link in
acme/widgets.” If Milo needs local access, look under **Waiting**.
Choose **Clone and allow** for a new GitHub clone, **Allow local changes**
for an existing clone, or **Decline**. Approval lets Milo start future
changes there until you turn off **Local changes** in **Agent settings →
Repositories**. GitHub permissions stay separate.

Each change gets its own checkout. Milo reports the result in the Inbox.
On a **Ready for review** proposal, choose **Review** to inspect the
change before deciding whether to publish. You can also open the run
from its local issue.

To [delegate publication](docs/reference/vcs.md#delegating-a-pull-request),
use a clone from the built-in GitHub connection. In Milo’s **Agent settings**,
**Open pull requests** and **Merge pull requests** start off for each
repository. Enable only the action you want and request it in Milo’s Inbox.
Milo can then act on its own change without asking again. A squash merge
requires approval of the published commit. Any checks must pass.

For [GitHub updates](docs/reference/vcs.md#following-a-github-issue-or-pull-request),
enable **Read GitHub** for a clone under **Agent settings → Repositories**.
Ask Milo to “Use the PR checks example to follow PR #42 in acme/widgets
every 15 minutes. Notify me when checks pass or fail.” The
[program](plugins/heiko-skills/skills/heiko-agents/examples/pr-checks/)
handles each check without a model or a checkout session. See **Triggers
and timers** for the next check.

## Files and settings

| Default location                                                | Contents                                     |
| --------------------------------------------------------------- | -------------------------------------------- |
| `~/.local/share/heiko/v2/plugins/heiko-agents/workspaces/milo/` | Link to Milo’s private workspace             |
| `~/.local/share/heiko/v2/`                                      | Sessions, checkouts, uploads and plugin data |
| `~/.config/heiko/`                                              | Sign-ins, preferences and interface settings |
| `~/.agents/skills/`                                             | Your personal skills                         |

`XDG_DATA_HOME` and `XDG_CONFIG_HOME` override the data and config roots.
To try a fresh data directory while keeping your sign-in, run
`XDG_DATA_HOME="$(mktemp -d)" heiko`.

## Android companion

The phone connects to Heiko running on your computer. Install the arm64
debug preview APK from a [release](https://github.com/cfcosta/heiko/releases)
or build it on x86_64 Linux with a phone connected to adb.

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
