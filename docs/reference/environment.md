# Command environments

Heiko issues `RunCommands` to personal sessions with an explicit checkout.
A session with just file access receives no launcher or local command
tools. Named agents can use explicitly granted MCP servers. Their local
servers run separately in a private home as described in
[MCP servers](mcp.md).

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

### When it applies

- direnv is on heiko's `PATH` (`Direnv::find`). Without it the plugin
  gives no launcher, and the project menu's entry says "direnv is
  not installed".
- The workspace a command runs in has an `.envrc`. Without one,
  commands start as they are and nothing waits.

### Asking

- The first time a run's workspace in a repository needs it and the
  person has not decided, the run hears `asked { repo, envrc }`: its
  composer's place shows "Load <repo>'s .envrc for agent commands?",
  the `.envrc` (its first 4 KiB), "Load it" and "Run without it".
  Commands wait for the answer.
- The answer is the plugin's setting `{ "repos": { "<repo>": true } }`,
  changed from the panel or its project menu's toggle "Load .envrc
  for agent commands" (`Act::Decide { repo, load }`). Turning it off
  stops loading every workspace of the repository (`off`); on loads
  them.

### Loading

- A workspace loads once a session, in the background, on the host's
  runtime: `direnv status --json` (a `foundRC.allowed` of 2, a denied
  `.envrc`, is `denied`; 1 is a failure, "direnv did not allow it"),
  then `direnv export json`.
- The runs in it hear `loading { since }` (a card, "Loading the
  repository's environment · .envrc · m:ss", "commands wait for it"),
  then `loaded`, or `failed { status, output }`: "direnv exited N" and
  direnv's last 12 lines, escapes removed, with Try again
  (`Act::Reload { run }`). Commands run without it until it loads.
- Records are stored with the run and pushed to the interface at once
  (`HostCx::publish`), from the run's first turn: no run event flows
  while a command waits.

### Commands

- Loaded and allowed (`launch_for`): `direnv exec <workspace> <shell>
  -c <command>`, with `DIRENV_CONFIG=<heiko's>`, `DIRENV_LOG_FORMAT=`
  (direnv's own lines silenced; the `.envrc`'s output still shows) and
  `direnv_layout_dir=<heiko's data>/plugins/heiko-direnv/layouts/<hash>`.
  Anything else: as it is.

### heiko's direnv configuration

`<heiko's data>/plugins/heiko-direnv/config`, written at start and on
every decision:

- `direnv.toml`: the person's (`$DIRENV_CONFIG`, else
  `$XDG_CONFIG_HOME/direnv`, else `~/.config/direnv`; `direnv.toml`,
  else `config.toml`) with every key kept and each allowed
  repository's workspaces directory added once to `[whitelist]
  prefix`. A file that does not parse fails the loads.
- `lib` and `direnvrc`: links to the person's, when they have them, so
  nix-direnv still loads.
- The person's allow and deny records (`$XDG_DATA_HOME/direnv`) are
  read by direnv as always and never written by heiko.

## Agents' sandbox

An agent's repository (ADR 0037) takes one launcher, heiko-agents', and
no other plugin's: its commands, and its stdio MCP servers, start inside
`bwrap` (`heiko_agents_host::sandbox`), one sandbox per command. Its MCP
servers take the sandbox through `heiko_ui_plugin::Unattended`, also when
no run asks for them; without a sandbox they do not start.

- **Seen:** the command's workspace, read-write, where it starts;
  `/nix`, `/usr`, `/bin`, `/sbin`, `/lib`, `/lib64`, `/etc`,
  `/run/current-system` and `/run/systemd/resolve`, read-only, where
  they exist; a private `/tmp`, `/dev` and `/proc`; the agent's home,
  `<data>/plugins/heiko-agents/homes/<agent>`, at `/home/agent`.
- **Not seen:** the person's home, their other repositories, heiko's data
  and settings (secrets included), `/run/user`.
- **Shared:** the network only (`--unshare-all --share-net`). The
  command dies with heiko (`--die-with-parent`) and has a session of its
  own (`--new-session`).
- **Variables:** heiko's own are dropped (`--unsetenv`) but for `PATH`,
  `LANG`, `LANGUAGE`, `LC_*`, `TZ`, `TZDIR`, `TERM`, `COLORTERM`, the
  pagers, `SHELL`, `USER`, `LOGNAME`, `LOCALE_ARCHIVE` and the
  certificate files. `HOME` is `/home/agent` and `TMPDIR` `/tmp`. What a
  command sets for itself (its terminal's) passes.
- `/etc` is there whole: it holds nothing the person's own processes
  cannot read, and DNS, certificates and users need it.
- **Without `bwrap`** on `PATH` there is no launcher, the host gives the
  agent's runs no `bash`, and the agent's page says why. heiko's Nix
  package puts `bwrap` on its `PATH`; the dev shell has it.
- **A `bwrap` that cannot make a sandbox** counts as none. As heiko
  starts, `bwrap` runs `true` with an agent's namespaces
  (`sandbox::check`); if that fails, the page gives bwrap's words. On
  Ubuntu 24.04 and later, AppArmor keeps unprivileged processes out of
  user namespaces (`kernel.apparmor_restrict_unprivileged_userns=1`)
  unless a profile allows `bwrap`.

## Tests

- `heiko-agent`: `Launch::argv`, and `Launchers` joining in order.
- `heiko-terminal`: a launcher's words run before the program.
- `heiko-tools-host` (`tests/exec_launch.rs`): the words and variables
  reach the command; no launcher, or a direct one, changes nothing; a
  held command starts once answered; a cancel ends the wait.
- `heiko-mcp` (`tests/stdio.rs`): a stdio server starts through the
  launcher, asked for the main workspace.
- `heiko-direnv`: the `direnv.toml` merge (every key kept, the person's
  prefixes then each root once, idempotent), the `launch_for` table,
  the host against a fake direnv (`tests/fixtures/fake-direnv.sh`), and
  the real direnv when it is on `PATH`, with its data in a temporary
  directory.
- `heiko-ui`: `tests/direnv.rs` (the host with the fake first on `PATH`)
  and `tests/direnv_ui.rs` (the question, cards and menu entry).
- `heiko-agents-host` (`tests/sandbox.rs`): `bwrap`'s words, the variables
  dropped and kept, a real command in a real sandbox when `bwrap` is on
  `PATH`, and a `bwrap` that cannot make one saying why;
  (`tests/agents.rs`) a sandbox for agents' repositories
  only, and none, said why, without `bwrap`.
- `heiko-ui` (`tests/host.rs`): an agent's runs without a sandbox declare
  no `bash`; the person's keep it.
