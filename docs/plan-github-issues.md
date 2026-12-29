# Plan: build ADRs 0087 and 0088

> Historical plan. [ADR 0091](decisions/0091-agent-workspaces.md) gives
> each agent its own local tracker. See the [VCS guide](reference/vcs.md)
> for current GitHub tools and pull request permissions.

This is the order of work for
[ADR 0087](decisions/0087-issues-are-github-issues.md) (a project's
issues are GitHub issues) and
[ADR 0088](decisions/0088-land-ship-merge.md) (land, ship, merge). The
boards in `docs/design/0087` and `docs/design/0088` are the reference
for every screen.

Each step is done in its own jj workspace. A step ends when it builds,
its tests pass (`cargo nextest run --release` for the crates it touches,
`heiko-plugin test` for the packages), workspace-wide clippy is clean,
and it is one jj commit, landed on `main` and pushed. No step keeps a
shim for the thing it replaces (no users, no migrations): old rows,
fields and actions are deleted, not kept beside the new ones.

Each step that changes a state machine first extends its hegel model.
Every case the model finds is also pinned as a plain test.

## What is there now

- **`plugins/heiko-std`** has the standard parts (`STD_PARTS` in
  `crates/plugins/heiko-luau-plugins/src/lib.rs`), among them `http`,
  which sends what `uses.network` allows. Secrets are per plugin
  (`runtime.rs` `secrets_of`): a request names a secret
  (`heiko.secret(name)`), and the host puts it in.
- **`plugins/heiko-github`** keeps the `github` secret from the device
  sign-in, fills `heiko.forge`, and has its own REST helpers
  (`github.luau`, 531 lines) and a fake GitHub (`test_support.luau`).
- **`plugins/heiko-issues`** keeps issues as `issue/<id>` rows in the
  project's store (`issues.luau`, `plugin.luau`, `graph.luau`), with the
  lifecycle model in `tests/lifecycle.luau`.
- **Rust** reads issues through `IssueBook` and `IssueHead`
  (`crates/heiko-ui-plugin/src/points.rs`), and `issue/` rows in
  `client_graph.rs`. `crates/heiko-ui/src/host/pull_request.rs` writes
  `Closes` from `github_issues`, and `refresh_pull_requests` with
  `watch_checks` polls each shipped run. `run_table.rs` keeps what was
  polled.
- **Words:** "Ready to land" for a top-level run is in
  `crates/heiko-ui-rune/src/bridge.rs`, `plugins/heiko-notify` and
  `plugins/heiko-test-stats`.

## Steps

### 1. `uses.github`: the host attaches the forge's token

- `Uses` gets `github: bool`. A request from such a plugin to
  `api.github.com` gets the token heiko-github keeps, read by the host
  from heiko-github's secrets. The plugin never sees it, and it goes to
  no other host.
- `heiko-plugin check` refuses `uses.github` together with a
  `network` entry for `api.github.com`, so there is one way in.
- Tests: the registry test of `uses`. One test in
  `heiko-built-in-tests` sends a request through the host and checks
  that the token went to GitHub only, and not to a plugin without
  `uses.github`.

### 2. `heiko.github` in the standard part

- Add `plugins/heiko-std/src/github.luau` and `"github"` to
  `STD_PARTS`, with `heiko.d.luau` types:
  - `rest`, `pages` and `graphql`;
  - conditional requests (ETag, `If-None-Match`; a `304` answers from
    the cache, kept in the plugin's store);
  - rate limits: wait on `Retry-After` and `x-ratelimit-reset`, and back
    off on the secondary limit;
  - pure helpers: the "Done when" task list read and written, heiko's
    `<!-- heiko … -->` body block, `repo#N` refs, the P0–P4 and type
    labels.
- Move the fake GitHub from heiko-github's `test_support.luau` into the
  standard part's test support, so every package tests against one
  fake. It covers issues, sub-issues, dependencies, labels, comments,
  pull requests, checks, GraphQL `since`, ETags and failures.
- heiko-github moves onto `heiko.github` and loses its own REST
  helpers. The forge contract does not change.
- Tests: cases and properties for every pure helper, the task list's
  round trip among them; heiko-github's tests on the shared fake.

### 3. The mirror: reading

- heiko-issues declares `uses.github`, and its job reads each GitHub
  repository of each project every minute. It sends one GraphQL query
  per repository for the issues changed since the last read, with their
  sub-issues, what blocks them, their labels, assignees and comments.
  The job also reads when the Issues page opens.
- The rows keep their shape (`issue/<repo>#<n>`): `id`, `title`,
  `column`, `type`, `links`, plus `number`, `repo`, `author`,
  `assignees`, `labels`, `comments`, `state_reason`. The 0087 rules
  apply: closed → Done; reopened → Ready; unseen and open → Ready.
  `rev` moves only when GitHub's answer changes the row.
- A project with no GitHub repository has no issues, and the page says
  so (`no-github`). When signed out, the page shows the device code
  (`signed-out`).
- Delete: the `is-` ids, `retired/` keys, `github_issues`,
  `issue_link_github`, the `link_github` action,
  `IssueBook::link_github`, `GithubIssueLink`, `forge.fetch_issue`,
  `ForgeIssue`. `IssueHead` gains the fields above. Rust readers
  (`client_graph.rs`, `ensure_issue_in`) take the new ids.
- Tests: the lifecycle model gains GitHub as a second writer that
  edits, closes and reopens issues between steps. `client_graph.rs`
  tests use `repo#N` ids.

### 4. The mirror: writing, the outbox and conflicts

- Every change (tool, action, hook, the phone's queued edits) goes in
  one transaction: the change is written to `out/<n>` with the values
  it replaced, and into the row. A sender, outside any transaction,
  sends the outbox in order, writes GitHub's answer and drops the
  change.
- Conflicts, per field, with GitHub first. Before a change is sent, the
  issue is read again. A field GitHub changed since the change was made
  becomes an inbox item ("Send mine", "Keep GitHub's"); the change's
  other fields go through. Each criterion, heiko's block and the rest of
  the body are fields of their own.
- An issue created offline is `<repo>#new-<n>` until GitHub numbers it.
  Then its row, links and runs move to the number. A run cannot start
  on it before that.
- A refused change (no access, deleted issue) is dropped, its row is
  read again, and the inbox says why.
- The board says how many changes wait (`github-unreachable`). The
  sender tries again each minute and when the person asks.
- Tests: the lifecycle model gains GitHub out of reach and a request
  that fails halfway. Its laws:
  - the outbox is sent in order;
  - no field GitHub changed is overwritten without the person;
  - every queued change is sent, held as an inbox item, or refused with
    a reason;
  - a `new-` id never reaches a run.

### 5. The inbox and the new run's picker

- The inbox's issue item lists every open issue assigned to the person
  in the project's repositories, including ones a run works on
  (`inbox-assigned`). It replaces "ready to pick up".
- A run's proposal to close its issue shows the comment it will post
  (`inbox-move`). A conflicting queued change is its own item
  (`inbox-conflict`).
- The new run's picker takes a pasted link to an issue in one of the
  project's repositories and refuses any other (`new-run`).
- Tests: the inbox's Luau tests on the fake; a client test of the
  picker's paste rule.

### 6. The issue screens

Follow the boards:

- board, list, graph (`issues-*`): refs, author marks, labels, comments,
  PR chips, the new mark, `P–`;
- issue (`issue`, `issue-run`): "Done when" as GitHub's task list, the
  GitHub thread and an "On GitHub" tab beside the run tabs, the panel
  links;
- new issue (`new-issue`): the repository first;
- close (`issue-close`): Completed or Not planned, with the reason posted
  as a comment;
- block (`issue-block`): an issue from any of the project's
  repositories, or something outside heiko;
- the project's Overview in place of Repositories
  (`project-overview`), and a Pull requests page (`pull-requests`);
- the phone (`phone-board`, `phone-issue`).

Look at each one in the real app beside its board, with screenshots on
headless sway.

### 7. Ship, merge and the closing line (0088)

- The words: "Ready to land" and "Land" only on a fork or a sub-agent.
  A top-level run says "Ready to ship", "In review" or "Ready to merge"
  (`bridge.rs`, heiko-notify, heiko-test-stats, and their tests). Wire
  and code names stay.
- The closing line. When a run's set is opened, and on each push to it:
  - in the issue's own repository the line is `Closes #N` when the issue
    is finished, and `Part of #N` otherwise;
  - in the other repositories it is `Part of owner/repo#N`.

  `pull_request.rs` and `PrDraftInput.closes` take the issue's ref from
  the run, not from `github_issues`. The Ship screen shows the line, and
  why it is not `Closes` yet (`ship`).

- With `Part of`, a merged set proposes Done; confirming it closes the
  issue on GitHub as completed.
- Shipping and merging are off while GitHub cannot be reached, and say
  why. Landing is not affected.
- Tests: the PR shipping model (`crates/heiko/tests/pr_shipping_model.rs`)
  gains the closing line. Its law: `Closes` exactly when the issue is
  finished at the last push.

### 8. Merges read from GitHub (0088)

- The mirror's query also reads pull requests whose branch starts with
  `heiko/` and that changed since the last read: their state, head,
  checks on that head, and review. heiko-issues hands them to the host
  as `heiko.cmd.ship.seen`.
- The host updates each run's set as `refresh_pull_requests` does,
  keeping 0082's revisions. A set that has all merged ends its run
  (`Ending::Merged`) and cleans up (0077 §3, 0078 §7), whether it merged
  in heiko or on GitHub.
- Delete `watch_checks` and the per-run poll. After heiko's own push or
  merge it reads the set directly once.
- Tests: the ship model gets GitHub reports in any order (a merge on
  GitHub, one of two merged, a push between reports, checks for an old
  head). Its laws:
  - a run ends Merged exactly when every PR of its set has merged;
  - a merge is offered only on current, passed checks.

  heiko-issues tests check what `ship.seen` is given.

### 9. beads and the end

- The beads import creates GitHub issues, slowly enough for the
  secondary rate limits. The beads export reads the mirror.
- One live check against a real GitHub repository, signed in with the
  device code, run by hand: create, edit, close, reopen and merge.
- Mark 0087 and 0088 built, and this plan done.

## Order and parallel work

Steps 1 and 2 come first, in order. After them, 3 → 4 → 5 is one line of
work, and the word change in step 7 can be done alongside it. Step 6
needs 3. The closing line in 7 needs 3, and 8 needs 3 and 7. Step 9 is
last.
