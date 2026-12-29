# Version-control tools (`heiko-vcs`, optional)

- Status: implemented in `crates/plugins/heiko-vcs`, on `jj-lib` 0.47.0,
  with its cards in the same crate.
- Design study: [jj-lib.md](../research/jj-lib.md).

## Working in a checkout

Add an existing local Git or colocated Jujutsu repository, or sign in
to GitHub and clone one. In **New run**, choose a checkout for a personal
session or a named agent. Each run works in its own jj workspace in
that repository. Reopening the run keeps the same checkout. To work in
another repository, start a new run.

Repository permissions start off for each agent. You can [approve a GitHub checkout
on first use](#requesting-a-code-change) or open **Agent settings →
Repositories** and turn on **Local changes** for a registered repository. The
local name appears with the GitHub name so you can distinguish clones
like `acme/api` and `other/api`. Choosing a checkout for one run
leaves these grants unchanged. Revoking a grant affects new changes.
Existing sessions keep their checkout. Removing a registration clears
its grants, so adding the folder again requires fresh permission.
Heiko's plugin checkout is never available to agents. You can also
open **Manage team → Settings** on the agent's row.

| Session                                              | Built-in coding tools for in-process models on Unix       |
| ---------------------------------------------------- | --------------------------------------------------------- |
| Personal with a checkout                             | File and VCS tools, plus `exec_command` and `write_stdin` |
| Named agent with a checkout                          | Confined file tools and VCS tools                         |
| **No checkout** or a run delivered through the Inbox | Confined file tools in a private run directory            |

A named agent's [workspace](../decisions/0091-agent-workspaces.md)
for programs, apps, skills and memory is separate from a run's checkout.
Luau plugins can read the selected checkout's `id` and `name` from
`env.run.checkout` when present.

There is no staging area. Each VCS tool snapshots file edits before it
runs. After editing a parser, for example, these calls inspect the working
copy and commit just the parser file.

```text
vcs_status {}
vcs_diff {"paths":["src/parser.rs"]}
vcs_commit {"message":"fix(parser): accept blank lines","paths":["src/parser.rs"]}
```

Commits stay on the run's own head. Shipping a local folder advances a
local `ship/<run-key>` bookmark. Shipping a GitHub clone opens a pull
request. Neither changes trunk directly.

## Requesting a code change

Send the request to the agent's Inbox and name the repository. A direct
chat cannot dispatch a change. The Inbox uses the agent's own local tracker.

1. Find a ready, unblocked issue with no runs using `issue_ready` and
   `issue_show`, or file one with `issue_create` and read the `issue`
   field. Only a work session can attach itself with `issue_open`.
2. Match the repository in `agent_repositories({}).repositories`. Use
   `repo` for the GitHub name and `name` for the local name. Clarify an
   ambiguous target. If access is already granted, use that entry as
   `repo` and go to step 4.
3. For a missing GitHub checkout, call
   `agent_request_repository({repo = "acme/widgets"})` once. The request
   stays under **Waiting** across restarts. Choose **Clone and allow**
   to clone through the built-in GitHub connection or **Allow local changes**
   to use an existing clone. **Decline** leaves access unchanged. The agent
   can do independent work or end its turn while waiting.
   On a `repository` answer, match its event ID to the request's `id`.
   Stop on `declined`. On `granted`, use the returned `repository` as `repo`.
4. Call `agent_change({issue = issue.id, repository = repo.id})` with
   the exact IDs. Retrying the same pair returns the same run. A second
   repository needs a separate issue.

The checkout reads its assignment with `issue_show({})` and commits locally.
The first result returns to the Inbox as a `change` event, even if the
agent is paused until later. The agent can check `issue_show({id = issue.id})`
for the latest state. GitHub permissions are separate.

For a one-time choice, open a ready issue and select **Set up run**.
Choose a checkout and send the request. This leaves the agent’s ongoing
repository access unchanged.

Choose **Review** on the Inbox proposal for a completed change. This
opens the review screen and leaves the proposal unanswered. You can
also open the issue, find **Runs**, select the run marked **working**
and choose **Review** when it is idle.

Choose **Prepare review** and check the changes before selecting
**Save bookmark** for a local folder
or **Open pull request** for a GitHub clone. For pull requests you also
[choose how later commits are published](#pull-requests).

## Delegating a pull request

A clone from the built-in GitHub connection offers two write permissions
in **Agent settings**. Both start off for each agent and repository.
Enable only the action you want and request it in the agent’s Inbox.
The agent can act without asking again.

- **Open pull requests** lets the agent prepare a proposal, push that
  revision once and open a PR. Use **Review** for later pushes. The agent
  cannot enable auto-push or request reviewers.
- **Merge pull requests** allows a squash merge. Heiko rechecks that the
  PR is open, out of draft and mergeable, with all local changes published.
  Both branches and the published commit must still match. A reviewer
  other than the author must approve that commit and have write access.
  Outstanding review requests, changes requested, and failing or pending
  checks or commit statuses block the merge.

Both actions require the agent’s own local issue started with `agent_change`
and the original **Local changes** grant. Revoking and restoring that grant
leaves the older change under your control in **Review**. The same applies
to work you started with **Set up run**. Stopping the turn or revoking a
permission blocks the next write. A request already sent can still finish.

If a PR opens and the reply gets lost, retry the same proposal. Heiko
looks for its branch, target, commit and publication marker before
attempting another creation. Check **Review** if GitHub is unavailable.

## Following a GitHub issue or pull request

Sign in with the built-in GitHub connection. In **Agent settings →
Repositories**, find the full name, such as `acme/widgets`, and turn
on **Read GitHub**. If no clones
are available, choose **Manage repositories → Add a repository**, clone
the repository in Heiko and return to grant access. This lets
one agent read individual issues and pull request status. A local folder
with a GitHub remote does not qualify. The **Local changes** setting
independently controls whether the agent can work in a checkout.

Ask in the agent's Inbox. Give it the repository, the number and whether
you mean an issue or a pull request. The Inbox tools use exact names from
`tools.agent_repositories({}).github`.

```luau
local issue = tools.github_issue({repo = "acme/widgets", number = 17})
local pr = tools.github_pull({repo = "acme/widgets", number = 42})
return {issue = issue.title, checks = pr.checks, review = pr.review}
```

For repeated checks ask the agent to adapt the
[PR checks example](../../plugins/heiko-skills/skills/heiko-agents/examples/pr-checks/).
It runs while Heiko is open and posts a notice the first time it sees
an open PR pass or fail for a commit. Repeated checks with the same
commit and outcome stay quiet. The program sends notices without a
model turn. In **Triggers and timers**, look for **Inbox notice** and
the next check time. **Wakes agent** means a new item can start a model
turn. Ask the agent to remove the trigger when you finish following the PR.

Clearing the grant stops further reads, including scheduled ones. It
does not remove earlier messages. The read tools have no operations
to create issues, change pull requests or merge branches.

## Setup

```rust
use heiko_agent::agent::Agent;
use heiko_vcs::{Identity, Vcs, VcsPlugin};

// An existing jj workspace:
let vcs = Vcs::open("/path/to/workspace", Identity::default()).await?;
// Or a new repository with an internal Git store (`jj git init`):
let vcs = Vcs::init("/path/to/new", Identity::default()).await?;

let agent = Agent::new(llm).plugin(VcsPlugin::new(vcs));
```

- `Identity` says who the commits and operations the tools write are
  by, and where the jj config they follow is (see "Identity and jj
  config"). The default is `heiko <heiko@localhost>` and reads no config.
- `Vcs::open` and `Vcs::init` are async: they load the workspace on
  tokio's blocking pool, so they need a runtime. Call them when you set
  up the agent, not inside a tool.
- `Vcs::init` makes a non-colocated repository: the Git store is in
  `.jj/repo/store/git`, and there is no `.git` beside `.jj`.
- `VcsPlugin::new(vcs)` adds all ten tools. In this standalone setup,
  every run uses the same workspace opened by `vcs`. The desktop host
  supplies a separate workspace and turn hooks for each checkout run.
- To use the coding tools on the same files, root `CodingTools` at the
  workspace directory.

## Identity and jj config

heiko follows the person's jj config exactly as the jj CLI (0.47.0) would
in the same workspace. heiko-vcs's `config` module ports jj-cli's
loading:

- Layers, lowest first: jj-lib's defaults; heiko's `Identity` (`user.name`
  and `user.email`); the system's `/etc/jj/config.toml` and
  `/etc/jj/conf.d/`; the variables the person's config overrides
  (`operation.hostname`, `operation.username`, `NO_COLOR`, `VISUAL`,
  `EDITOR`); the person's config; the repository's; the workspace's;
  then the variables that override every file (`JJ_USER`, `JJ_EMAIL`,
  `JJ_TIMESTAMP`, `JJ_RANDOMNESS_SEED`, `JJ_OP_TIMESTAMP`,
  `JJ_OP_HOSTNAME`, `JJ_OP_USERNAME`, `JJ_EDITOR`, `JJ_PAGER`). So heiko's
  identity names a commit only when nothing else sets `user.name` or
  `user.email`.
- The person's config is `~/.jjconfig.toml` when it exists, then
  `config.toml` and the `.toml` files of `conf.d/` (in name order) in
  `$XDG_CONFIG_HOME/jj` or `~/.config/jj`. `JJ_CONFIG`, a list of
  files and directories, replaces all of them, and the system's too.
- The repository's and the workspace's configs are where jj 0.47 keeps
  them, outside the repository: `repos/<id>/config.toml` and
  `workspaces/<id>/config.toml` in jj's config directory, named by
  `.jj/repo/config-id` and `.jj/workspace-config-id`. heiko reads them
  with jj-lib's `SecureConfig::maybe_load_config`, as any jj command
  does, and makes a config id only where `jj git clone` or
  `jj git init` would: when a clone, an import or a local repository's setup
  writes the repository's `trunk()` (see "Checkouts" and "Setting up a
  local repository").
- `--when` scopes resolve once the repository is known, against the
  canonical workspace and repository paths, the home directory (for
  `~`), the host name and the variables. heiko runs no jj command, so a
  `--when.commands` scope never holds.
- Settings are built when a workspace loads, in its job: a `Vcs` finds
  its workspace's repository first (`WorkspaceLoader::repo_path`), as
  jj does, then loads it with the settings for that repository and
  workspace. A `CheckoutRepo` builds its main workspace's settings when
  it opens, and a clone or an import again once it has written the
  repository's config. A run workspace that `add_workspace` makes is written with
  the main workspace's settings, as `jj workspace add` does, then opened
  again with its own. Config changes reach a `Vcs` or `CheckoutRepo`
  opened after them.
- jj-lib builds the commit signer from the same settings, so with the
  person's `signing.*` heiko's commits are signed as jj would sign them.
  `~/` at the start of the paths it reads (`signing.key`,
  `signing.backends.ssh.allowed-signers` and `revocation-list`) is the
  `JjEnv`'s home directory, as jj expands it with its own.
- heiko adds jj-cli's defaults (from its `src/config/misc.toml`) for the
  jj-cli settings it reads, just above jj-lib's: the person's config
  overrides them as it would the CLI's.
- Snapshots follow jj-cli's snapshot options: `snapshot.auto-track`, a
  fileset read from the workspace root with the person's
  `fileset-aliases` (a later layer's alias replacing an earlier one's);
  `snapshot.max-new-file-size`, in bytes or as `<n><unit>` (`1MiB`),
  where 0 means no limit; and the ignore patterns jj applies before the
  workspace's `.gitignore` files: Git's `core.excludesFile` (a relative
  path from the workspace root, `~/` for the home), or when it is unset
  `git/ignore` under `$XDG_CONFIG_HOME` or `~/.config`, then the Git
  store's `info/exclude`. Git's config is read as jj's gix reads it,
  from the `JjEnv`, never the process: the system's `gitconfig`
  (`GIT_CONFIG_SYSTEM`, `GIT_CONFIG_NOSYSTEM`), `git/config` under the
  config directory and `~/.gitconfig` (or `GIT_CONFIG_GLOBAL`), the Git
  store's `config`, includes, then `GIT_CONFIG_COUNT`'s variables. A
  malformed `snapshot.auto-track` or `snapshot.max-new-file-size` fails
  the snapshot with an error naming the setting (and the file that set
  it), so every tool fails until it is fixed, as every jj command
  would. A checkout's Git store is heiko's own, so its `info/exclude` is
  not the source checkout's.
- Files are written and shown as jj writes them. jj-lib's working copy
  reads `ui.conflict-marker-style`, `working-copy.eol-conversion` and
  `working-copy.exec-bit-change` from the workspace's settings, so
  checkouts and restores write conflicts, line ends and
  executable bits as the config says. `vcs_diff`, `vcs_status`'s diff
  and a checkout's diff show a conflicted file's markers in
  `ui.conflict-marker-style` too, merged with the store's `merge.*`
  options, as `jj diff --git` does, with `diff.git.context` lines of
  context (three by default).
- jj-cli settings heiko does not follow in a repository it owns, each
  because heiko's own design decides what they would:
  `remotes.<name>.auto-track-bookmarks` and
  `git.track-default-bookmark-on-clone` (a checkout tracks every
  upstream branch, so trunk follows upstream, ADR 0015);
  `git.abandon-unreachable-commits` and
  `git.record-synthetic-predecessors` on an update (an update keeps
  what upstream dropped, and catch-ups leave it behind, so a chat's
  `@` is never abandoned under it). A local repository is the person's,
  so there heiko imports Git's refs as their jj does, with all three
  (ADR 0043, decision 4; see "Setting up a local repository");
  `snapshot.auto-update-stale` (heiko always moves a stale workspace's
  files, as `jj workspace update-stale` does); `git.colocate` (a checkout's layout is
  heiko's; jj 0.46 also reads it in `jj workspace add`, which makes the
  new workspace a Git worktree when the current one is colocated, and
  heiko's run workspaces always are, see "Checkouts");
  `git.push` and `revsets.git-push` (a push names its remote, `origin`,
  and the one branch it sends, as
  `jj git push --remote origin --bookmark <branch>` would, so neither the default remotes nor the
  default revset applies); `aliases.*` (heiko runs no jj command);
  `experimental-advance-branches` (heiko moves trunk and run heads
  itself); `diff.git.show-path-prefix` (heiko's diff readers
  need the `a/` and `b/` prefixes); `revsets.short-prefixes` and
  `revsets.log` (heiko shows 12-character ids and resolves prefixes in
  the whole repository); `templates.*`, `ui.*` presentation, editors
  and pagers, which a model has no use for, including
  `templates.commit_trailers`, which needs jj-cli's template
  language.
- The environment is a value, `JjEnv`: config directory, home
  directory, system directory, host name, user name and variables.
  The desktop app reads the process environment with
  `Identity::from_environment` and offers that identity to plugins through
  the `heiko.identity` service.

## Threading

- jj-lib's futures are not `Send`. Much of their work is blocking file
  and object I/O. So each `Vcs` keeps its workspace behind an async
  lock, and each job takes the lock and runs on tokio's
  `spawn_blocking`, which drives jj-lib's futures with `pollster`
  ([ADR 0028](../decisions/0028-async-all-the-way-blocking-only-in-spawn-blocking.md)).
  Jobs on one workspace run one at a time, in the order they asked, and
  no thread waits between them.
- A tool future only awaits its job. It never holds jj-lib types across
  an await.
- A panic in jj-lib is caught in the job. The tool returns
  `jj-lib panicked: <message>` as its error, and the next job loads the
  workspace again.
- Clones of a `Vcs` share the workspace and its lock.
- A `Checkout` is the repository's handle for async code: `run` takes
  the repository's turn, which every handle on it shares, and runs the
  job on `CheckoutRepo`, the blocking API, in `spawn_blocking`.
  `CheckoutRepo` is reached only there, and in tests.
- All tools are `ExecutionMode::Sequential`. A batch of calls runs in
  order, so `vcs_commit` and then `vcs_log` in one turn see each other.
- Every operation that writes to a repository takes the repository's
  lock first, and holds it until the operation is written and the
  files are checked out: each tool's snapshot and transaction, and
  each `CheckoutRepo` write (`update`, `add_workspace`,
  `add_workspace_from_snapshot`, `forget_workspace`, `abandon_between`,
  `remove_head`, `push_branch`). Runs work in
  workspaces of one repository at the same time, and two operations
  that started from the same one would fork jj's operation log: a
  commit two of them rewrote
  would be divergent, and a bookmark two of them moved conflicted.
  Under the lock they happen one after another. The lock is
  `.jj/repo/heiko.lock`, held with `flock`, so it holds between threads
  and between processes. Reads take no lock.
- In a local repository, each tool's snapshot and each `CheckoutRepo`
  write imports Git's refs first, under both locks, as the jj CLI does
  in a colocated workspace (see "Setting up a local repository").
- Under it, heiko also takes the lock jj-cli 0.46.0 takes around its Git
  import and export in a colocated workspace,
  `.jj/repo/git_import_export.lock`: around an import of Git's refs and
  the operation it goes into, and around writing each operation with
  the export and the `HEAD` and index reset that follow it. A tool
  takes it before it snapshots, as the CLI does, and holds it until the
  tool's operation is written. So a `jj` command and heiko never write
  the Git store at once: each waits for the other. Fetching and pushing
  over the network happen outside it, as in the CLI.
- The locks are taken in one order: `heiko.lock`, then
  `git_import_export.lock`, then a working copy's own lock. The CLI
  takes the second and then the third, and never `heiko.lock`, so no two
  holders wait on each other in a circle.

## Tagged operations

Every operation heiko writes in a repository, from the one that makes it
on, says it is heiko's (ADR 0043, decision 6), so heiko can tell the
person's own `jj` commands from its own in the operation log:

- It carries the operation attribute `heiko.op` (`HEIKO_OP_ATTRIBUTE`),
  whose value is the version of heiko-vcs that wrote it.
- Its description starts `heiko: ` (`DESCRIPTION_PREFIX`), so
  `jj op log` shows whose it is:

  | Description                             | Written by                                            |
  | --------------------------------------- | ----------------------------------------------------- |
  | `heiko: vcs_<tool>`                     | a write tool                                          |
  | `heiko: snapshot working copy`          | a tool's or a turn's snapshot, a local setup's        |
  | `heiko: import git refs`                | in a local repository, a write's import of Git's refs |
  | `heiko: import git head`                | a local setup, as `jj git init` imports `HEAD`        |
  | `heiko: checkpoint`                     | a turn's end (`end_turn`, `commit_all`)               |
  | `heiko: move onto`                      | a catch-up (`Vcs::move_onto`)                         |
  | `heiko: make the repository`            | `CheckoutRepo::init`, `Vcs::init`                     |
  | `heiko: import`                         | a clone or an import                                  |
  | `heiko: update`                         | `update`                                              |
  | `heiko: add workspace <name>`           | `add_workspace` or a local setup                      |
  | `heiko: name the main chat's workspace` | opening a checkout made before it had one             |
  | `heiko: forget workspace <name>`        | `forget_workspace`                                    |
  | `heiko: abandon <n> changes`            | `abandon_between`                                     |
  | `heiko: remove bookmark <name>`         | `remove_head` of a branch                             |
  | `heiko: move run heads to refs/heiko`   | opening a checkout whose runs' heads were bookmarks   |

- jj-lib writes an operation of its own when it makes a repository or
  a workspace (`add workspace '<name>'`). heiko makes both without it:
  the operation that adds a workspace's working-copy commit is heiko's,
  and the workspace's working copy starts there.
- `is_heikos(op)` tells whether heiko wrote an operation: it carries
  `heiko.op`. Two kinds of operation carry no one's tag. The root
  operation, which every repository starts from, is no one's, so it is
  not heiko's. A merge (an operation with several parents) is what jj-lib
  writes when it loads a repository whose operation log forked
  (`reconcile divergent operations`), in heiko or in a `jj` command,
  whichever loads it first. It is heiko's when every operation it merges
  is. The person's own operations come in as its parents.
- `vcs_undo` reads the tool's own attributes (`heiko.vcs.tool` and
  `heiko.vcs.undo`).

## Scoping rules

- **Ids only.** Arguments that name a change take a change id or a
  commit id, or a unique prefix of either:
  - change ids use jj's letters `k` to `z`;
  - commit ids use hex digits.
  - Revsets, `@`, bookmark names and tags are refused. A model cannot
    write a query that is arbitrarily expensive.
- **Snapshot first.** Every tool snapshots the working copy before it
  reads or writes. The snapshot is its own operation, marked as a
  snapshot, and only happens when files changed. It stands when the
  tool then fails or refuses.
- **The working copy only.** The write tools change only the
  working-copy change (`@`) of this workspace, and they only add new
  changes on top of it.
- **Immutable commits are refused.** A commit is immutable as jj says:
  the root commit, or an ancestor of what the config's
  `immutable_heads()` names. jj's default is `trunk()` (`main`,
  `master` or `trunk` on `origin` or `upstream`, or the default
  branch a clone wrote into the repository's config), tags, and
  untracked remote bookmarks and tags (the internal `git` remote left
  out); the person's `revset-aliases` can say otherwise. A `trunk()`
  that names something the repository lacks, as a bookmark it does not
  have, is `root()` instead, as jj makes it after warning; heiko has no
  one to warn. One that does not parse fails the tools that read it. A write tool fails with
  `The working-copy commit <id> is immutable` when `@` is one of them,
  and one that cannot read `immutable_heads()` fails naming it.
- **Tagged operations.** Each write is one operation, described as
  `heiko: vcs_<tool>`. It carries the workspace name, `heiko.op` (as every
  operation heiko writes, see "Tagged operations"), and the operation
  attribute `heiko.vcs.tool = <tool>`. `vcs_undo` uses these tags, never
  the description.
- **New files are tracked as jj would track them.** The snapshot
  takes jj's snapshot options from the config, as the jj CLI does (see
  "Identity and jj config"). With jj's defaults it tracks every new file
  that no ignore file names, so there is no staging, except a new file
  larger than `snapshot.max-new-file-size` (1 MiB by default,
  `MAX_NEW_FILE_SIZE`): it stays out of `@`, and `vcs_status` names it
  under `Left out of @ (new files over <size> are not snapshotted)`
  with its size, in jj's format (`1.0MiB`). A new file that
  `snapshot.auto-track` does not match stays out too, as the person
  asked, and is not listed, as an ignored file is not.
- **Stale working copies.** When an operation in another workspace
  rewrote this workspace's commit, the next tool or turn
  first moves the files to the rewritten commit, as jj's
  `workspace update-stale` does, with what was edited on disk since the
  last snapshot merged on top, as a rebase would: an edit to a file the
  rewrite changed too becomes a conflict. heiko-vcs never forks the
  operation log itself (see "Threading"). Another program can, as a
  `jj` command run by hand can. When that leaves the working copy on an
  operation the repository's head does not descend from, or leaves
  `@`'s change divergent (two operations rewrote `@` at once, and jj
  merged both), the tools fail with `The working copy is stale: ...`
  and ask for the user to update the workspace: either side of a
  divergent `@` may hold the run's work, so they keep both.

## Results

Every tool returns compact text for the model and a JSON `details`
value for callers. The model never sees `details`.

A change appears in text as one line:

```
<change id, 12 letters> <commit id, 12 digits> [@] [(empty)] [(conflict)] [(divergent)] [(immutable)] [[bookmarks]] <first line of the description>
```

An empty description shows as `(no description set)`. Bookmarks are
the commit's local bookmarks, such as `[main]`, in brackets and
separated by commas. A run's head is not a bookmark (see "Run heads"),
so no row names one. In `details`,
a change is a `ChangeInfo`:

| Field          | Meaning                                     |
| -------------- | ------------------------------------------- |
| `change_id`    | full change id                              |
| `commit_id`    | full commit id                              |
| `description`  | full description, ending in a newline       |
| `empty`        | the change touches no files                 |
| `conflict`     | the change has unresolved conflicts         |
| `immutable`    | see "Scoping rules"                         |
| `working_copy` | the change is this workspace's working copy |
| `divergent`    | other visible commits share its change id   |
| `bookmarks`    | its local bookmarks, sorted                 |

A changed path is a `ChangedPath`:
`{ "path": "src/lib.rs", "kind": "added" | "modified" | "removed" }`.

## Read tools

### vcs_status: `{}`

- Text: the working-copy line, one `Parent (@-):` line for each parent,
  then either `The working copy has no changes.` or
  `Working copy changes:` with one `A`, `M` or `D` line for each path.
  Then conflicted paths, and new files too large to snapshot, if there
  are any.
- Details: `working_copy`, `parents`, `changes`, `conflicts` (paths),
  `too_large` (`{ "path", "size" }`, the size in bytes), `diff` (`@`'s
  diff as `vcs_diff` gives it, which the text leaves out) and
  `truncated`.
- Conflicts are structured jj data. Some materialize without markers,
  including empty-v-deleted files. Unchanged contents, including a
  same-byte rewrite, remain conflicted. Edits can remove markers;
  `vcs_restore` can select a committed side; `vcs_resolve` can explicitly
  accept a markerless file's current native materialization.
- Cancelling redundant native merge terms does not list an untouched
  path as changed, in status, diff, commits, or turn snapshots.

### vcs_diff: `{ change?, paths?, offset?, limit? }`

- `change` defaults to the working copy. The diff is against the
  change's parent, or against the merge of its parents.
- `paths` limits the diff to those files and directories. Each path is
  relative to the workspace root. An absolute path must be inside the
  workspace.
- Text: Git-style unified diff with three lines of context by default. It includes
  `new file mode`, `deleted file mode`, mode changes, and
  `Binary files ... differ`. Conflicted files show jj's conflict
  markers.
- A change with no diff returns `No changes in <change line>.`
- `offset` starts at byte zero by default and rounds down to a UTF-8
  character boundary. `limit` defaults to 50 KiB and is clamped to
  1–51,200 bytes. Pass `next_offset` as `offset` to continue a truncated
  diff with the same change and paths.
- Details: `change`, `files`, `diff` (without the continuation note),
  `truncated`, `offset`, `next_offset` and `total_bytes`.

### vcs_log: `{ limit? }`

- Lists the working copy and its ancestors, newest first, without the
  root commit. There is one change line for each row.
- `limit` defaults to 10 and is clamped to 1..=100. When there are more
  changes, the text ends with
  `[Showing the newest N changes. Use limit=M for more]`.
- Details: `changes`, `more`.

### vcs_show: `{ change }`

- Text: `Change ID`, `Commit ID`, `Author`, one `Parent:` line for each
  parent, then `Flags:` when any flag is set, then the full description
  indented by four spaces, then the diff, as for `vcs_diff`.
- Details: `change`, `parents`, `author` (`name`, `email`), `files`,
  `diff`, `truncated`.

## Write tools

### vcs_describe: `{ message }`

- Replaces the working-copy change's description. The change id stays
  the same.
- Trailing whitespace is trimmed and one newline is added, as jj
  stores descriptions. An empty message clears the description.

### vcs_commit: `{ message, paths? }`

- Does what `jj commit -m` does: describes the working-copy change, and
  then starts a new empty change on top of it as the new `@`. Files do
  not change.
- With `paths` (files or directories, relative to the repository root,
  `.` for everything), it does what `jj commit -m <message> <paths>`
  does: the described change keeps `@`'s change id but only what `@`
  changes under those paths, its parent's version of the rest; the new
  `@` on top holds the rest of the work, so files still do not change.
  This lets the model commit unrelated edits apart.
- An empty message is refused: `The description must not be empty`. So
  are empty `paths` (`Name at least one path …`), and paths `@` does
  not change, naming what it does change.
- Details: `committed`, `working_copy`, and `left`: the paths still
  changed in the new `@`, in path order (empty without `paths`).
  For the card, also the committed change's `parent`, its `files`,
  `diff` and `truncated` against that parent (as `vcs_show` has them),
  and `left_files`, `left_diff` and `left_truncated`: what the new `@`
  holds on top of it.
- The card draws the stack the commit made: closed, a small graph and
  the subject; open, `@` with what stayed in it, the new change with its
  message and files, and the parent below.
- Use a Conventional Commits message for each change a reviewer should
  see separately. In a checkout run, `vcs_commit` advances the run's
  head and reports the committed paths to the host immediately.

### vcs_new: `{ message? }`

- Starts a new empty change on top of the working copy, with an
  optional description. The old change keeps its description. Files do
  not change.

### vcs_restore: `{ paths, from? }`

- Makes `paths` in the working copy match `from`. By default `from` is
  the working copy's parent. Files that `from` does not have are
  deleted. Other paths are not changed.
- At least one path is required. `.` restores everything.
- The files on disk are updated. Details: `restored` (the paths that
  changed) and `working_copy`.

### vcs_resolve: `{ paths }`

- Explicitly accepts the current native materialization of selected
  markerless file conflicts, including empty and binary files. File
  presence and executable mode follow jj-lib's checkout materialization.
- At least one path is required. `.` matches everything; directories
  select their conflicted descendants. Paths already resolved are no-ops.
- A marked or non-file conflict refuses the entire selected resolution.
  Its markers require an edit, or a committed-side selection through
  `vcs_restore`. Nothing else is implicitly accepted.
- Details: `resolved` (accepted paths) and `working_copy`. The resolution
  remains in `@` until `vcs_commit`; `vcs_undo` can undo the resolution.

### vcs_undo: `{}`

- Undoes the newest operation that these tools made in this workspace,
  in the way that `jj undo` does. It merges the parent's view over the
  current one, so file edits made since that operation are kept.
- Snapshots are skipped, and so are operations that an earlier
  `vcs_undo` already undid. Calling it again undoes the operation
  before that one.
- It refuses when the newest operation that is not a snapshot was not
  made by these tools in this workspace. For example, the user's own
  `jj` commands, another workspace, the initial repository setup, or
  a host operation such as a turn's checkpoint or a catch-up with
  trunk (`Vcs::move_onto`).
  So a run never undoes work that it did not do.
- The undo records `heiko.vcs.undo = <operation id>` on its own
  operation.
- Details: `operation` (the id that was undone), `tool`,
  `working_copy`.

## ls

The plugin also marks what `@` changes in each result of the coding
tools' `ls` (`tools.md`, "ls"). After an `ls` of a directory inside the
workspace, it snapshots the working copy and gives each entry that
differs from `@`'s parents a `change` in the result's details: a file's
`added` or `modified`, and `modified` for a directory with any change
under it. The model's text stays as `ls` wrote it. When the snapshot
fails, or the directory is outside the workspace, the listing goes on
unmarked.

## Error strings

In these messages, `<rev>` and `<path>` stand for the argument as the
model gave it, and the real message puts it in backquotes.

| Tool            | Condition                          | Message                                                                                                                                                |
| --------------- | ---------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ |
| all             | cancelled before starting          | `Operation aborted`                                                                                                                                    |
| all             | jj-lib panicked                    | `jj-lib panicked: <message>`                                                                                                                           |
| all             | stale working copy                 | `The working copy is stale: another process changed this workspace's commit. ...`                                                                      |
| ids             | not an id                          | `<rev> is not a change id or a commit id. ... revsets are not accepted.`                                                                               |
| ids             | unknown change or commit           | `No change matches <rev>`, `No commit matches <rev>`                                                                                                   |
| ids             | ambiguous prefix                   | `Change id prefix <rev> is ambiguous; give more of it` (or `Commit id prefix`)                                                                         |
| ids             | divergent change                   | `Change <rev> is divergent; pass a commit id instead`                                                                                                  |
| ids             | abandoned change                   | `Change <rev> is hidden (abandoned)`                                                                                                                   |
| paths           | absolute, outside the workspace    | `<path> is outside the repository`                                                                                                                     |
| paths           | `..` or not a valid path           | `<path> is not a path inside the repository`                                                                                                           |
| write tools     | `@` is immutable                   | `The working-copy commit <id> is immutable`                                                                                                            |
| `vcs_commit`    | empty message                      | `The description must not be empty`                                                                                                                    |
| `vcs_commit`    | `paths` that `@` does not change   | `The working copy changes none of <paths>. It changes: <paths, or nothing>`                                                                            |
| restore/resolve | no paths                           | `Name at least one path ("." matches everything)`                                                                                                      |
| `vcs_resolve`   | marked or non-file conflict        | `<path> has markers or a non-file conflict. Edit it or use vcs_restore to select a committed side; vcs_resolve accepts only markerless file contents.` |
| `vcs_undo`      | newest operation is not the tools' | `The last operation was not made by the vcs tools in this workspace ("<description>"); ...`                                                            |
| `vcs_undo`      | concurrent operations              | `The operation log has concurrent operations here; ask the user to undo from the operation log`                                                        |

## Checkouts

A clone lives under `<repos>/<forge>/<owner>/<name>/` in heiko's
data directory. Runs work in separate worktrees.

| Path           | What it is                                                                                    |
| -------------- | --------------------------------------------------------------------------------------------- |
| `main/`        | The jj repository, colocated with its Git store (`.jj` beside `.git`), and its main workspace |
| `runs/<name>/` | One jj workspace per run, named by the host, and a Git worktree of `main/.git`.               |

A `Layout` says where these are (`CheckoutRepo::layout`): the
repository's directory, the runs' directory, and the main workspace,
its name and directory. A checkout heiko owns has the layout above
(`Layout::of_clone`): the repository's directory is the main
workspace's. A local repository (`Layout::local`, `local` set) is the
person's folder, with the main workspace and the runs' in heiko's
data directory, where the caller says (see "Setting up a local
repository").

The main workspace is `heiko-main` (`MAIN_WORKSPACE`,
`CheckoutRepo::main_workspace`, `main_dir`). Runs use their own
workspaces. When the host builds a repository launcher for a clone,
it catches the main workspace up to trunk. It leaves a local
repository's main workspace in place. A new clone has no `default`
workspace.
Where `heiko-main` is taken, `main_workspace_name` picks `heiko-main-<n>`,
the smallest `n` from 2 that is free; a checkout then keeps the name its
main directory's working copy has.

A checkout made before had its main workspace in `default`, in `main/`.
Opening it renames that workspace, as `jj workspace rename heiko-main`
would in `main/` (jj-cli 0.46.0's `commands/workspace/rename.rs`):
under heiko's lock, jj's Git import/export lock and the working copy's
lock, the workspace store first, then the view, in one operation
(`heiko: name the main chat's workspace`), then the working copy. The
working-copy commit, the files in `main/`, Git's `HEAD` and index
there, and `.jj/heiko-moved-onto` stay as they were: the operation moves
no working copy, so it resets neither `HEAD` nor the index. Each step
is skipped once done, so a rename cut off between steps is finished by
the next open: it applies while the working copy in `main/` names
`default`, and when the view has the new name already, the name is the
one the workspace store gives `main/`.

`main/` is colocated as `jj git init --colocate` makes a repository, so
`jj` and `git` both work in it:

- Upstream's branches are remote-tracking branches,
  `refs/remotes/origin/<branch>`, which jj imports as `<branch>@origin`,
  each tracked by the bookmark of the same name. Its tags are tags, and
  `refs/remotes/origin/HEAD` names its default branch. `origin` holds
  upstream's URL (or, for a local source, its path) and no fetch
  refspec.
- Every operation heiko writes exports the bookmarks and tags to Git's
  `refs/heads/` and `refs/tags/`, and, when it moved the `@` of the
  workspace it was written in (a tool's, a snapshot's, the one
  `add_workspace` makes), points Git's `HEAD` there at `@-` and resets
  the index to it, with `@`'s new files added as intent to add, as the
  jj CLI does after each command in the workspace it runs in. Only
  that workspace's: an operation that rewrites another workspace's `@`
  leaves that workspace's `HEAD` where its files are, and the workspace's next
  tool, moving its stale files to the new commit,
  moves `HEAD` too, in an operation of its own (`heiko: reset git head`,
  a snapshot's kind, which `vcs_undo` passes over) when no snapshot
  goes with it, as `jj workspace update-stale` does. A workspace
  renamed in the operation did not move. `git status` in `main/` and
  in each run's workspace shows `@`'s changes, and `git ls-files` lists
  `@`'s new files, which nix flakes need.
- Runs' heads are Git refs, `refs/heiko/runs/<run id>`, never branches or
  bookmarks: `git branch -a` and `jj bookmark list` do not show them
  (see "Run heads").
- Each run's workspace is also a Git worktree of `main/.git`, so `git`,
  nix flakes and build scripts that ask Git work in it (ADR 0043). jj
  0.46.0's `git::create_worktree` runs `git worktree add`, so heiko
  writes the files itself, laid out as Git's `gitrepository-layout`
  has them: `main/.git/worktrees/<id>/` with `gitdir` (the absolute
  path of the workspace's `.git`), `commondir` (`../..`) and `HEAD`,
  and `runs/<name>/.git`, `gitdir: <absolute path of that folder>`.
  The paths are absolute, so the repository's config is never changed
  (jj's relative ones turn on `extensions.relativeWorktrees`). The id is
  the workspace's name with every character but letters, digits, `-`
  and `_` made `-`, its last 64 characters for a long name,
  and `-2`, `-3` and so on when taken. `add_workspace` and
  `add_workspace_from_snapshot` make the worktree first, with `HEAD` on
  jj's unborn placeholder (`ref: refs/jj/root`), and the operation that
  adds the workspace points it at `@-`; they write `.jj/.gitignore`
  there too. The jj CLI finds the workspace colocated
  (`jj git colocation status`), and its export, which detaches every worktree's
  `HEAD` on a branch it moves, finds heiko's detached already.
- A run workspace that is not a whole worktree (one made before runs
  had them, one whose making was cut off, one whose worktree the person
  removed) is made one again when the checkout opens and when
  `add_workspace` opens it again: the files it lacks are written, a
  worktree folder that names the workspace is used again, `HEAD`
  becomes the parent of the commit the workspace's files are at, and
  the index follows, in one `heiko: reset git head` operation when the
  view's record of that `HEAD` changes. The workspace in the Git
  store's own working tree is never linked: a clone's main workspace, a
  local repository's `default`. `forget_workspace` removes the
  worktree folders that name that workspace, and its `.git`, never
  another's: unlike `git worktree prune`, which jj's `unlink_worktree`
  runs, it leaves alone a worktree whose folder is gone. The person's
  `git worktree prune` keeps heiko's, whose folders exist.
- A new run's workspace shares its files' blocks with heiko's other
  workspaces where the filesystem can (Btrfs, XFS with reflinks, APFS;
  ADR 0061). Before jj checks the commit out, each plain file of the
  commit that the main workspace or another run's holds
  unchanged is cloned from it: the source's tree has the same file at
  that path, and the file on disk is a regular file with the size and
  modification time jj recorded at the source's last snapshot. A clone
  is `FICLONE` on Linux and `fclonefileat` on macOS, never a copy or a
  link, and gets the mode jj's checkout gives (`0o644` or `0o755`).
  Symlinks, conflicts, paths under `.git` or `.jj`, and files no source
  holds are written by jj's `check_out`, which leaves the clones in
  place. A snapshot that tracks no new files then hashes the clones;
  when its tree is not the commit's, a second `check_out` rewrites what
  differs from the store. A probe clone in the new workspace's `.jj`
  comes first: where it fails (ext4, tmpfs) nothing is cloned. Sources
  are on the new workspace's device and made whole; the person's own
  checkout is never one, and a source's record is read from a copy, so
  nothing in a source is written.

- `Checkout::clone(url, token, root, identity)` makes the checkout at
  `root` by fetching every branch and tag of `url` with gix, as
  `jj git clone --colocate` would. The token answers the server's
  request for credentials and is not written anywhere. A failed clone
  removes `root`. As `jj git clone` does, when `origin/HEAD` names a
  branch the clone has, the repository's config (`repos/<id>/config.toml`
  in the person's jj config directory, made when there is none, with
  what it held kept) gets
  `revset-aliases."trunk()" = "<branch>@origin"`, so `trunk()` and `immutable_heads()` name
  upstream's default branch whatever it is called. Nothing is written
  without a jj config directory. An import writes it the same way, the
  source's default branch standing for the remote's. An update leaves
  it as it is, as `jj git fetch` does, though trunk follows a new
  default branch. jj 0.46.0 refuses to clone when the person's own
  `trunk()` names a remote bookmark: it resolves `immutable_heads()`
  in the still-empty repository, without the fallback to `root()` its
  other commands have. heiko clones, and falls back as those commands
  do.
- `Checkout::open_or_import(source, root, identity)` opens the checkout at
  `root`, or makes it from the local repository at `source` (a checkout,
  a linked worktree or a bare repository) as if cloned from it. No
  `git` is needed: the object files are hard-linked (they never change
  once written), the branches and tags written as a fetch would write
  them, the branch `HEAD` names made `origin/HEAD`, and `shallow`
  (where a shallow clone's history starts) copied. Cloning and
  fetching go through gix; only pushing runs `git`, through jj-lib
  (see "Pushing").
- `update(from)` brings in what changed at the source since the import
  or the last update: from the checkout (`UpdateFrom::Checkout`) or
  from a remote (`UpdateFrom::Remote`, a fetch through gix). The
  remote-tracking branches and tags become the source's: those the
  source deleted go. A remote's or a bare repository's `HEAD` comes too,
  so trunk follows a new default branch; a detached one leaves no
  default branch. A checkout's does not: it names the branch checked
  out there, so trunk stays on the branch the import's `HEAD` named. It
  returns trunk before and after (`Updated`). Runs keep their
  workspaces and commits.
- `trunk()` is the commit new runs start from: the bookmark of the
  branch `origin/HEAD` names, else `main`, `master` or `trunk`, else
  the root commit; in a local repository, the branch its setup chose
  first (see "Setting up a local repository").
- `add_workspace(name, base)` makes `runs/<name>` on a new empty commit
  on top of `base` and checks out its files. When `base` was rewritten
  since the caller read it, the workspace starts on the commit that
  `base`'s change names now, so the old commit does not come back beside the new one. It is
  one operation, `heiko: add workspace <name>`, after the workspace's
  Git worktree is made. `forget_workspace(name)` removes it as
  `jj workspace remove` does: it drops it from the view, then from the
  workspace store (`.jj/repo/workspace_store`), then its Git worktree,
  then deletes the directory; its commits stay. (`jj workspace forget`
  keeps the store's entry, for `jj undo`; heiko deletes the directory,
  so there is nothing to point back at.)
- A run's workspace is one heiko made: the workspace store has it in its
  directory under `runs/`. `workspaces()` lists those, and only those:
  never the main workspace, and never one the person made with
  `jj workspace add`, wherever they put it. `forget_workspace` leaves the
  main workspace and the person's alone, and never deletes a
  directory the store gives another workspace.
- These calls block. Call them off the async executor.

## Inspecting a folder

Before a folder on this computer becomes a local repository
(ADR 0043), `local::inspect(path, identity)` says what heiko found there,
or why it refuses the folder (`local::Refusal`) and what to add
instead. It only reads, with gix, and with jj-lib for a jj repository:
nothing in the folder changes, not even Git's index, which `git
status` refreshes. Git's config is the repository's own, plus the
person's excludes file found as a snapshot finds it; the rest of the
person's Git config is not read. `inspect_blocking` is the same call
for a job that already runs off the executor.

The checks run in this order, and the first that holds is the answer:

| Refusal                         | When                                                                                                                               |
| ------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------- |
| `Missing`, `NotAFolder`         | The path is not there, or is a file.                                                                                               |
| `Unreadable { path, reason }`   | The folder, its repository or its jj config could not be read.                                                                     |
| `NotARepository`                | No Git or jj repository holds the folder. heiko does not offer to make one.                                                        |
| `Bare`                          | The folder is a bare repository, or inside one.                                                                                    |
| `Worktree { main }`             | A linked Git worktree, or a jj workspace other than the repository's own; `main` is the main checkout (none when it is bare).      |
| `Inside { root }`               | A folder inside a repository, `.git` included; `root` is the repository's folder.                                                  |
| `JjNotColocated { root, hint }` | A jj repository whose Git store is not checked out at its root; `hint` is `jj git colocation enable`.                              |
| `Lfs { found_in }`              | `filter=lfs` in a `.gitattributes` of `HEAD` or the index, in the root's `.gitattributes` or `info/attributes`, or a `.lfsconfig`. |
| `Submodules { paths }`          | Gitlinks in `HEAD` or the index, or a `.gitmodules` in the working tree or `HEAD`.                                                 |

The nearer of the folder's `.jj` and its Git repository decides which
repository it is in, as each tool finds its own: the nearest ancestor
with a `.jj`, and Git's discovery. Whether one is listed already is the
host's check.

Otherwise it returns `Found`:

- `kind`: `Git`, or `Jj` for a jj repository colocated with Git (its
  Git store checked out at its root, as `jj git colocation status`
  says).
- `root`: the repository's folder, symbolic links resolved, as
  `git rev-parse --show-toplevel` prints it.
- `branch`: the checked-out branch, one with no commits yet included;
  none when `HEAD` is detached, as it is in a colocated jj repository.
- `origin`: `remote.origin.url`. The forge's plugin says which of its
  repositories it names (`Forge::repository_of`): heiko-github takes an
  HTTPS, HTTP, `git://` or SSH URL, or `user@host:owner/name`, on
  `github.com` (`www.` and `ssh.` too), with or without `.git`.
- `commits`: how many commits `HEAD` reaches.
- `uncommitted`: the paths `git status --porcelain` lists, renames off:
  changed and staged files, and untracked ones, an untracked folder
  (one holding nothing tracked) as one path ending in `/`. Ignored
  files are left out. gix's own collapsing takes a folder whose
  tracked files are all deleted for untracked, which git does not, so
  heiko collapses the untracked files itself.
- `trunk`: the branch `origin/HEAD` names, when it exists; else, in a
  jj repository, the first bookmark by name (local, or on a remote
  other than Git) at the commit `trunk()` names, when that is not the
  root; else the checked-out branch. jj's view is read at its one
  operation head; with several, jj's `trunk()` is skipped, since
  merging them would write.

## Setting up a local repository

`Checkout::setup_local(found, layout, identity, progress)`
(`CheckoutRepo::setup_local`) sets jj up in the folder `local::inspect`
found, where it is, colocated with its `.git` (ADR 0043). `layout` is
`Layout::local(folder, main_dir, runs_dir)`: the caller picks both
directories in heiko's data directory; `local::runs_dir_name(parent,
folder)` names the runs' directory after the folder, made unique, and
the setup records the name, which is never made again from the folder.
`progress` hears of each step (`local::Step`) before it starts, and
breaking stops the setup (`SetupStopped`).

In a Git repository the steps are `jj git init --colocate`'s there
(jj-cli 0.46.0's `commands/git/init.rs`), each a `heiko: …` operation:

| Step         | What it does                                                                                                                                                                                                                                                  |
| ------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ImportRefs` | jj's repository on the folder's `.git` (`init_external_git`), `.jj/.gitignore`, `default` on the root commit, and Git's branches and tags imported with nothing abandoned and the person's `auto-track-bookmarks` (`heiko: import git refs`).                 |
| `Snapshot`   | Git's `HEAD` imported and `default`'s `@` made a new commit on it, its working copy reset with no file written (`heiko: import git head`); the files snapshotted with the person's snapshot settings; Git's refs imported again; the `trunk()` alias written. |
| `Workspace`  | The main workspace, `main_workspace_name` over the names the repository has, made as a run's is: a Git worktree of the folder's `.git` at `main_dir`, then the jj workspace on a new commit on the root (`heiko: add workspace <name>`), after an import.     |
| `Record`     | heiko's state, `.jj/repo/heiko/state.json` (`local::State`): `repo_id` (a new UUID, kept when the file was there), `main_workspace`, `runs_dir`, the runs' directory's name, and `trunk`, trunk's branch (below).                                             |

- Unlike `jj git init`, heiko never moves Git's `HEAD` or index in the
  folder (ADR 0043, decision 1): the CLI resets the index after its
  snapshot, heiko leaves it as it was. `HEAD` stays symbolic: the view
  records it for `default`, so the person's next `jj` command finds it
  imported, as after `jj git init`. heiko's own workspaces are worktrees,
  where `HEAD` and the index follow heiko's working copies as in a clone;
  `crate::colocate` never resets them in a local repository's main
  working tree, whatever writes there.
- With the person's `remotes.origin.auto-track-bookmarks`, the import
  tracks `origin`'s matching branches as jj's does: a bookmark is made,
  or moved forward, for each, and goes out as their branch. Those are
  the only refs a setup changes, the ones `jj git init` changes too.
- The `trunk()` alias is jj's: the first of `upstream` and `origin`
  with a `refs/remotes/<remote>/HEAD` decides, and when that names a
  branch, `revset-aliases."trunk()"` is `<branch>@<remote>` in the
  repository's config. Neither: no alias, and jj's own `trunk()`
  applies.
- A folder that is a colocated jj repository already keeps its
  repository as it is: Git's refs are imported (with the person's
  settings, as their next `jj` command would), no snapshot of their
  `default`, no alias, then the main workspace and heiko's state.
- After setup, each tool's snapshot in a local repository imports Git's
  refs after it, as the jj CLI does (`heiko: import git refs`, written in
  the tool's workspace, whose files move when the import rebased its
  `@`), and each `CheckoutRepo` write imports them before it, with the
  person's `git.abandon-unreachable-commits`,
  `git.record-synthetic-predecessors` and `auto-track-bookmarks`; what
  stood on commits Git rewrote or abandoned is rebased unless it is
  immutable (jj-cli's `rebase_mutable_descendants`). A commit the
  person amends with `git commit --amend` after heiko imported it is
  abandoned when their setting says so, and what heiko stood on it moves
  to its parent; with the setting off it stays. Git's amend keeps the
  change id jj wrote in a commit's header, so an amended commit of
  heiko's, kept, is one change twice, divergent, and heiko refuses to move
  onto it. Exports detach `HEAD` on its commit before moving the
  branch it names, as jj's do (`check_and_detach_head`).
- Trunk's branch is chosen once, at the `Record` step, and kept in
  `state.json` (ADR 0043, decision 6): of the bookmarks, local or on a
  remote other than Git, at the commit jj's `trunk()` names, with the
  person's config and the alias the setup wrote, the branch inspecting
  found for trunk (`Found::trunk`) or the checked-out branch when one of
  them is there, else the first by name; when `trunk()` is the root
  commit or no bookmark is there, the checked-out branch; none with a
  detached `HEAD`. A local `CheckoutRepo`'s `trunk_name()` and `trunk()`
  take it before the default branch and `main`, `master` or `trunk`.
  The main workspace stays on the root commit: no run works in it.
- `CheckoutRepo::open_local(layout, identity)` opens it again, with the
  main workspace `state.json` names (`NotSetUp` without one),
  making heiko's workspaces whole worktrees where they are not.
- A local `CheckoutRepo`'s `root()` is the person's folder: a caller
  that keeps files of its own per checkout keeps them elsewhere.

All or nothing (ADR 0043, decision 10): a setup that fails or is
stopped takes away what it added, and the folder's refs, `HEAD`,
index, config and files are as before:

- `.jj`, when the setup made it, with the repository config directory
  jj-lib's `SecureConfig` made for it (`remove_repo_config_dir`) and
  the folders above it it made; in a jj repository of the person's,
  its operation heads, its workspace store and `.jj/repo/heiko` as they
  were;
- the refs it made: jj's under `refs/jj/`, and the branches and tags
  its exports made for bookmarks an import created (the person's
  `auto-track-bookmarks`), while they are where the export put them;
  and the folders in `.git` it made for them;
- the worktree's folder in `.git/worktrees/` and the main workspace's
  directory, the runs' directory and the folders above them it made.

Objects it wrote may stay in `.git/objects` as unreachable loose
objects until Git collects them, and in a jj repository of the
person's, the operations, index files and commit metadata it wrote stay
in jj's content-addressed stores (`op_store`, `index`, `store/extra`),
which no operation head reaches. Every `.jj` heiko makes (a setup's, a
checkout's, a run's workspace's) appears whole with `.jj/heiko-making` and
its `.gitignore` in it, made aside and renamed into place, and loses
the mark as its maker's last step; one taken away is renamed aside
first, so no `.jj` is left without its mark half deleted. A `.jj` that
has the mark is one a crash cut off: a checkout whose `main/.jj` has it
is not a checkout, and is made again; a run's workspace with it is made
again on its next add. A setup keeps a journal of what it did in the
Git store, `.git/heiko-setup.json`, written whole before each thing it
notes is done: what the folder had (refs, reflogs, `HEAD`, the person's
operation heads and workspace store), what its exports will make or
move, and the `.jj` and heiko folder it is about to make. A setup cut off
by a crash leaves it, and `.jj/heiko-making` or `.jj/repo/heiko/making` in
a `.jj` it made (`local::unfinished`): inspecting the folder sees the
Git repository it was, and the next setup undoes the cut-off one from
its journal, as a failed setup undoes itself, in a jj repository of the
person's too, then starts again. One cut off after it ended well, while
it took its marks off, is finished instead. Undo is safe to cut off and
run again: the person's operation heads go back before heiko's go, and
what it writes back it writes whole. The checks are in
`tests/local_setup.rs`.

## Local repositories in the host

`Host::add_local(folder, progress)` inspects a folder, sets up jj if
needed and registers the repository. `HostConfig::local_storage` puts
the main and run workspaces under `<repos>/local/`. Adding a folder
does not start a run. A local folder ships by bookmark even when its
Git store has an `origin`.

## Runs and turns

`RunWorkspace::into_checkout` supplies the run directory, file tree,
turn hooks and VCS tools. At start, the host opens the run's workspace.
When it needs to create it, it uses the most recent successful snapshot
or starts on trunk. It records the run's base once in
`refs/heiko/bases/<run id>`.

At each `TurnEnd`, `Vcs::end_turn` snapshots the working copy. The run
records `Snapshot` with the turn and commit id, or `SnapshotFailed` with
the turn and error. A snapshot can include uncommitted changes.

Before stopping with pending edits, the model gets one more opportunity
to commit them. If work remains at a normal stop or a run limit, the
host asks the model for a description from the task and diff, then calls
`Vcs::commit_all`. A failure, including an oversized untracked file,
is recorded as `CommitFailed`.

## Run heads

`heiko_vcs::Head` distinguishes `Head::Run(run id)` from a branch such as
`Head::Branch(trunk)`. A run's commits move its own head.

A branch's head is its local bookmark. A run's is not a bookmark
([ADR 0043](../decisions/0043-local-repositories-in-place.md)): the jj
CLI exports every local bookmark to `refs/heads/` in a colocated
repository, so in a repository of the person's own a run's bookmark
would be one of their branches. Instead:

- While the run's workspace exists, its head is that workspace's `@-`
  (none while that is the root commit). The first point of a run's head
  (a commit, a turn's end or a catch-up) records
  that the workspace is the run's: the file `.jj/heiko-run` in the
  workspace names the run, and goes with the workspace's directory.
  From then on the head moves with `@-`: the model's `vcs_commit`, a
  rewrite from another workspace, and `vcs_undo`, which moves `@` back
  with the view, all move it.
- After each operation heiko writes (`colocate::commit`, under the
  repository's lock and jj's import/export lock), and after a tool
  call that wrote none, heiko writes the Git ref
  `refs/heiko/runs/<run id>` with gix at that commit. `git branch -a`,
  `git push --all` and `jj bookmark list --all-remotes` never show it,
  and jj's import (heiko's, or the person's `jj git import`) leaves
  `refs/heiko/` alone, so it never becomes a bookmark. The ref also keeps
  the commit from Git's garbage collection, but jj does not count it:
  with no bookmark on them, a run's commits are abandoned by an import
  with `git.abandon-unreachable-commits` (the person's `jj git fetch`)
  when a remote branch they were under went away. A pull request's
  branch holds copies, not the run's own commits. An operation stands if its
  refs fail to write: they are written again after the next one, and
  while the workspace exists the head is read from it.
- `forget_workspace` writes the ref before removing the workspace.
  Subsequent reads follow the stored commit's change id to its visible
  successor. A missing commit or a hidden one with no visible successor
  names no head.
- `CheckoutRepo::run_heads` lists the runs with a ref or a workspace
  that is theirs; `remove_head` deletes the ref and the workspace's
  record with no jj operation.
- A checkout from before kept runs' heads as `heiko/<run id>` bookmarks.
  Opening it (`CheckoutRepo::open`) moves each local `heiko/<run id>`
  bookmark with no remote of that name (a pull request's branch fetched
  back has one, and stays) to its ref, at the same commit, and removes
  the bookmark, with the `refs/heads/heiko/<run id>` jj exported for it,
  in one operation, `heiko: move run heads to refs/heiko`. The refs are
  written before the operation, from the bookmarks it has not removed
  yet, so an open cut off between the steps is finished by the next. A
  bookmark with conflicting commits named no head, and goes with no
  ref. Such a run's workspace is not recorded as its until its next
  turn's end: until then its head is the ref.

## Moving onto trunk

`Vcs::move_onto(onto, head)` rebases the workspace's changes through
`@` onto a full commit id and updates the specified head. Its `Rebase`
result reports the changes, conflicts and resulting head.

## Pushing

A checkout pushes to the repository it was cloned from with jj-lib's
`push_updates`, which runs `git push` on the checkout's Git store. This
is the one place heiko runs `git`; the Nix package puts it on `heiko-ui`'s
`PATH`, and `git.executable-path` in the person's jj config names
another, as for jj. `Remote { url, token }` says where:

- The token reaches `git` through the child's environment alone:
  `GIT_CONFIG_COUNT` sets `credential.helper` to an empty value, which
  drops the person's own helpers so none stores the token, then to a
  shell helper that answers `get` with `x-access-token` and
  `$HEIKO_GIT_TOKEN`. `GIT_TERMINAL_PROMPT=0` keeps `git` from asking.
  The token is never written to a file or put on a command line.
- The Git store's `origin` is rewritten before each push to hold the
  URL and nothing else. Without a fetch refspec, `git push` writes no
  remote-tracking ref of its own: a pull request's branch stays out of
  the checkout until a fetch brings it.
- `CheckoutRepo::upstream()` is GitHub's trunk as the last fetch or push
  left it: what `<trunk>@origin` names.
- `CheckoutRepo::replay(commits, onto)` copies commits (oldest first, each on
  the one before) onto `onto`: each copy's tree is jj's three-way merge
  of the copy before (`onto` for the first), the commit's parent tree,
  and the commit's tree. Copies keep the description and author and get
  new change ids, so they never make the originals divergent once a
  fetch brings them back. They are written in a transaction that is
  dropped, so no operation records them and they stay hidden; the Git
  store keeps them under jj's `refs/jj/keep/`. The first copy that would
  hold a conflict refuses with `VcsError::WouldConflict(paths)`.
- `CheckoutRepo::prepare_push(branch, expected, copy)` signs the copies
  when configured and records the proposed commit and lease.
  `CheckoutRepo::push_branch(remote, push)` accepts the expected remote
  tip (an absent branch for `None`) or an already completed push to the
  same commit. Any other tip fails the lease.
- The person's jj config applies as `jj git push` applies it (jj-cli
  0.46.0's `commands/git/push.rs`), with jj-cli's defaults
  (`git.private-commits = "none()"`, `git.sign-on-push = false`, and
  its `revset-aliases`):
  - `git.private-commits` is a revset, parsed with the person's
    `revset-aliases` and `fileset-aliases`, their email for `mine()`,
    and the main workspace for `@`. `replay` refuses, before making
    any copy, when a commit it would copy is in it:
    `VcsError::PrivateCommit`, naming the newest such commit (change
    id, commit id, first line) and the revset. The revset is evaluated whole, as
    jj 0.46 evaluates it, so an `at_operation()` in it that names an
    operation off the repository's line (a concurrent or unpublished
    one) sees that operation's commits.
  - With `git.sign-on-push`, `prepare_push` signs the copies under
    `copy` that `replay` made and that are the person's own (their
    author's email is `user.email`), with `signing.*`, as jj's
    `signing.behavior = "own"` would, as new hidden copies.
  - A revset in the config that does not parse or resolve fails the
    push with an error naming the setting (`VcsError::ConfigRevset`).

## Pull requests

Use **Review** to publish a change yourself.

1. Preparing a pull request fetches from GitHub and replays the run's
   commits onto the upstream default branch. A conflict stops preparation
   with the affected paths. The first branch is `heiko/<run-key>`.
2. Choose how to handle later commits before opening this pull request.
   Named agents default to manual pushes. The built-in draft for personal
   runs defaults to automatic pushes. Choose **Turn on auto-push** or
   **Turn off auto-push** to change the selection for this pull request.
3. Creating the pull request checks the run tip and replay base against
   the draft, pushes the prepared branch and opens the pull request.
4. With auto-push enabled, Heiko pushes later commits to that pull request
   automatically. In manual mode, choose **Push update**. Both paths replay
   only new commits onto the last published tip and push with a lease. If
   any previously published commit was rewritten or dropped, the update stops.

The host handles shipping and credentials. The ten VCS tools have no
fetch, push or pull request operation.
