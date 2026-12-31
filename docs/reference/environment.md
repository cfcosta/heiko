# Command environments

Heiko issues `RunCommands` to every session with a checkout. Its commands
run as the person, with every file and key they can reach. A session
without a checkout, such as an agent's Inbox, receives no launcher or
local command tools. An agent's MCP servers run separately in a private
home as described in [MCP servers](mcp.md).

## The extension point

`HostHalf::launcher` provides a launcher for a checkout.
`Host::launcher_of` combines launchers in registration order. Each
`Launcher::launch(dir)` can wait for a decision or a load. Its `Launch`
adds a command prefix and environment variables. Later variables
override earlier ones.

- `RunCommands::Direct` lets the terminal run commands as given.
- `RunCommands::Through` carries a `RepoLauncher`. The terminal uses
  its launcher in the change directory. MCP stdio servers with a
  relative working directory use the launcher in the main workspace.
  The server's own environment settings apply last.
- `WorkspaceDir` supplies a directory for the session's files. Possessing
  this service alone cannot start direnv. Cancelling a terminal call
  while it waits for the environment prevents the command from starting.

## heiko-direnv

Heiko lists registered repositories in direnv settings, even before a
checkout has been populated. It looks for `.envrc` in the actual change
when starting work there. If
`direnv` is missing from the host's `PATH`, the settings page explains
why loading is unavailable. Commands start normally in a checkout
without a `.envrc`.

### Permission and scope

The first command that needs the environment waits for a decision.
The composer and inbox show the first 4 KiB of the file. **Load it**
allows direnv in all changes for that repository, including
future changes to the file. **Run without it** keeps commands running
with the default environment.

The host checks the run, repository ID and preview revision against
the pending question. The answer takes effect once Heiko saves it.
Multiple changes share one answer. You can change it in direnv settings.
Reusing a repository's display name for a new checkout registration
does not transfer permission.

### Loading and retrying

Each authorized checkout runs `direnv status --json`. A denied
`.envrc` stays denied. A file outside the whitelist produces a failure.
Otherwise the host runs `direnv export json` in the checkout. A command
waits while the environment loads. Repeated requests during a load
schedule a single retry. Revoking access or closing a checkout cancels
its load and releases waiting commands.

On success, the launcher uses `direnv exec <workspace> <shell> -c <command>`.
On failure, commands use the default environment and **Try again**
retries the authorized load. The failure card includes the last 12 lines
of output with terminal escapes removed.

### Configuration

Heiko writes its own `DIRENV_CONFIG` under
`<data>/plugins/heiko-direnv/config`. The configuration combines the
person's `direnv.toml` with the checkout directory prefixes they allowed.
Heiko links the person's `lib` and `direnvrc` when present, so tools
such as nix-direnv still work. Heiko leaves the person's direnv allow
and deny records untouched. It sets `DIRENV_LOG_FORMAT` to an empty
string and gives each checkout its own `direnv_layout_dir` outside
version control.

## Named agents

An agent runs commands only in a change on a repository where the person
turned on **Local changes**. Turning it off stops new changes. It does not
take the shell from a session that already started. An explicitly
granted local MCP server starts under `bwrap` with the agent's private
home at `/home/agent` as its only persistent writable directory. It
has no checkout mount. A missing or unusable `bwrap` disables these
servers. The host checks it by running `true` with the sandbox flags.

The sandbox shares the network and creates a private temporary
directory, devices and process namespace. It mounts system directories
including `/etc`, `/usr` and `/nix` read-only where available. It
drops inherited environment variables except those listed by
`heiko_agents::sandbox::kept`, including executable search paths,
locale, terminal and certificate settings. It sets `HOME` to
`/home/agent` and `TMPDIR` to `/tmp`.

## Tests

- `heiko-direnv` tests saved grants, failed writes, stale answers,
  cancellation and coalesced loads against a fake direnv. It also
  checks the real program when installed.
- `crates/heiko/tests/direnv.rs` exercises the launcher in full sessions.
- `tests/ui/client_direnv_settings.luau` and
  `tests/ui/client_direnv_contributions.luau` exercise the settings
  page and live review controls.
- `crates/plugins/heiko-agents/tests/sandbox.rs` checks the sandbox.
  `crates/plugins/heiko-mcp/tests/stdio.rs` covers stdio launchers.
