# 0087: Issues are GitHub issues

- Status: accepted. Not built yet. Replaces the storage of
  [0048](0048-a-todo-plugin-like-beads.md) ("the plugin's own SQLite")
  and the optional GitHub Issue linking of
  [0077](0077-pr-centric-multi-repo-landing-and-issues.md) §4. Keeps the
  columns of 0077, the runs and proposed moves of
  [0075](0075-projects-an-inbox-issues-and-runs.md), and the edits and
  hand moves of [0079](0079-the-person-edits-and-triages-issues-without-a-run.md).
  Adds a part to the standard part of
  [0058](0058-heiko-has-a-standard-part.md). Amended the same day with
  the screens (below): changes wait when GitHub cannot be reached, and
  the inbox lists the issues assigned to the person.
- Date: 2026-12-13

## Context

heiko-issues keeps a project's issues in its own store, one
`issue/<id>` row each, with ids like `is-4e1b`. Nobody outside heiko
sees them. The person's repositories are on GitHub, where their issues,
their teammates and their pull requests already are. ADR 0077 bolted
GitHub on beside the board: an issue can list `github_issues` by hand,
and only to write `Closes owner/repo#N` into a pull request. Nothing
calls `forge.fetch_issue` outside tests, and no screen calls
`link_github`. Two trackers, one of them private, is one too many.

Three things stand in the way of reading GitHub from heiko-issues:

- **The token is heiko-github's.** A plugin's secrets are its own
  (`runtime.rs`, `secrets_of`), so heiko-issues cannot send heiko-github's
  token, and a package cannot `require` another (0058).
- **GitHub's code is in one plugin.** The REST requests, the paging and
  the form encoding are in `plugins/heiko-github/src/github.luau`, where
  only heiko-github can use them.
- **heiko has no cache for requests.** No ETag, no conditional request,
  no sync. Jobs and the store are the only tools.

GitHub now has what heiko's graph needs: sub-issues (an epic and its
children) and issue dependencies ("blocked by"), both through REST.
Issue types and issue fields are for organizations only, so a
personal repository has labels and nothing else.

What reads issues outside the plugin reads one shape: the book
(`project_data().issues`, `IssueHead` in `heiko-ui-plugin/src/points.rs`),
and the plugin's `issue/` rows (the graph query, the phone's replica and
the edit form). If the plugin fills those from GitHub, the rest of heiko
stays as it is.

## Decision

### Issues are kept on GitHub

A project's issues are the GitHub issues of its repositories that are on
GitHub. GitHub is where an issue is kept; heiko keeps a mirror of it.
An issue made in heiko is made on GitHub, and one made on GitHub shows
in heiko.

A project with no repository on GitHub (local only, or no repository)
has no issues: it shows no Issues page, its runs have no issue, and the
issue tools are not given to its runs. heiko-issues keeps no issue of
its own.

An issue's id is `<repo>#<number>`, the repository's name within its
project (`heiko-agent#12`). The id names it in tools, the book, the run
it is on and the branch heiko pushes (`heiko/heiko-agent-12-<slug>`).
A tool given `#12` takes it in the run's repository.

### What GitHub holds, and what heiko holds

| heiko                                 | Kept as                                                                                                                                                                                  |
| ------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| title, description, comments, labels  | the issue's own                                                                                                                                                                          |
| criteria ("done when")                | a task list under a `Done when` heading in the body; ticking a box on GitHub checks the criterion                                                                                        |
| `blocks`                              | GitHub's issue dependencies (`blocked_by`)                                                                                                                                               |
| `parent`, an epic                     | GitHub's sub-issues                                                                                                                                                                      |
| `found_while`, `related`              | a line in heiko's block at the foot of the body (`<!-- heiko … -->`), which GitHub also shows as a mention                                                                               |
| priority                              | a label, `P0` to `P4`                                                                                                                                                                    |
| type                                  | a label: `bug`, `feature`, `task`, `epic`, `chore`                                                                                                                                       |
| maker                                 | heiko's block says `agent` and the run it was made in; GitHub's author is always the person, whose token makes it                                                                        |
| Done, and why                         | closed (`completed`, or `not_planned` for a duplicate or a won't-do), with the reason as a comment                                                                                       |
| Ready, In progress, In review, Blocked | **heiko's alone**, kept by heiko-issues for each id                                                                                                                                      |
| what it waits on outside heiko        | heiko's alone                                                                                                                                                                            |
| runs, proposed moves, `starting/`     | heiko's alone                                                                                                                                                                            |

GitHub sees an open issue or a closed one. Which open column an issue
is in is heiko's: no label, no project board. The columns move as 0075,
0077 and 0079 say. Two moves come from GitHub:

- an issue closed on GitHub is Done, and its runs stay its runs;
- an issue reopened on GitHub is Ready.

An open issue heiko has not seen before is Ready. heiko makes the
labels `P0`–`P4` and the type labels in a repository the first time it
needs them.

### `heiko.github` in the standard part

The standard part gains `heiko.github`: GitHub's API, for any plugin
that declares `uses.github = true`.

- **The token stays the forge's.** A plugin with `uses.github` names no
  secret. The host puts the token of the plugin that fills `heiko.forge`
  into the request, and only into one to `api.github.com`, which the
  declaration lets the plugin reach. No Luau sees the token. heiko-github
  still signs in and keeps it.
- **Requests:** `rest(method, path, body?)` returns
  `{ status, json, headers }`, and a failure as a value, in words.
  `pages(path, key?)` follows the `Link` header. `graphql(query, vars)`
  returns the data or the errors.
- **Conditional requests:** given a store, `rest` keeps each GET's
  `ETag` and sends `If-None-Match`, and a `304` answers from what was
  kept. GitHub does not count a `304` against the rate limit.
- **Limits:** a `403` or `429` with `retry-after` or an empty
  `x-ratelimit-remaining` is an answer that says when to ask again, not
  an error to retry at once.
- **Pure helpers:** an issue ref read and written (`owner/repo#n`,
  `repo#n`, `#n`); a remote to `owner/repo`; a Markdown task list read
  and rewritten in place; heiko's block in a body read and rewritten.

heiko-github moves its own requests, paging and encoding onto
`heiko.github`. Its fake GitHub (`src/test_support.luau`) becomes the
standard part's, so heiko-issues' tests use the same fake.

### The mirror

heiko-issues mirrors each project's GitHub issues into its store, as the
same `issue/<id>` rows it keeps today. The graph, the book, the graph
query, the edit form, `row_revision = "project"` and the phone's replica
read them as before.

- **Reading:** a job asks each GitHub repository of each project, every
  minute, for the issues changed since it last asked, with their
  sub-issues, what blocks them and their labels: one GraphQL query a
  repository. It also asks after each of its own writes, and when the
  Issues page opens. A row changes only when GitHub's answer changes it,
  and then `rev` moves.
- **Writing:** a tool, an action or a hook that changes an issue puts
  the change in the project's outbox (`out/<n>`) and writes it into the
  row at once, in one transaction, so every screen shows it. A sender
  outside any transaction sends the outbox in order; for each change
  GitHub takes, a short transaction writes GitHub's answer into the row
  and drops the change. While GitHub cannot be reached, changes wait in
  the outbox, the board says how many, and the sender tries again each
  minute and when the person asks. A change GitHub refuses (no right to
  the repository, the issue deleted) is dropped, its row is read again,
  and the inbox says why.
- **Conflicts, field by field, GitHub first:** each change keeps the
  value of each field it replaced. Before it is sent, the issue is read
  again. A field GitHub changed since is not overwritten: the change to
  that field waits as an inbox item that shows both values, with "Send
  mine" and "Keep GitHub's". The change's other fields go through. A
  criterion, heiko's block and the body are fields of their own, so a
  ticked box on GitHub and a new line in heiko both stay.
- **A new issue** made while GitHub cannot be reached has the id
  `<repo>#new-<n>` until GitHub numbers it; then its row, its links and
  its runs take the number. A run cannot start on it before that.
- **Columns, runs and moves** are written in the store only, as today.

The mirror is a cache: deleting it loses nothing but the open columns,
the runs and the moves, which were never on GitHub.

### What goes

- `github_issues`, `issue_link_github`, the `link_github` action,
  `IssueBook::link_github` and `GithubIssueLink`: an issue is a GitHub
  issue, so a pull request closes it by its own ref.
- `forge.fetch_issue` and `ForgeIssue`.
- The `is-` ids and `retired/` keys.

A pull request from a run writes `Closes #12` for an issue in its own
repository, and `Closes owner/repo#12` for an issue in another of the
project's repositories (`pull_request.rs`, `PrDraftInput.closes`).

beads' import makes GitHub issues, slowly enough for GitHub's secondary
rate limits. beads' export reads the mirror.

### The screens

The boards are in [`docs/design/0087`](../design/0087/), drawn with the
look of 0075 and one scenario throughout. Where they differ from 0075's:

- **Ids are GitHub refs** (`heiko-agent#212`) everywhere: cards, the
  list, links, tool rows, the new run's sentence. Cards show the
  author's mark, labels, comments and each pull request with its checks.
  An issue made by a run shows the spark mark and "from" the issue its
  run worked on. An issue new on GitHub since the person last looked
  has a mark, and `P–` until it has a priority.
- **The project** has **Overview** in place of Repositories (each
  repository with its GitHub name, the checks on its default branch,
  its open issues and pull requests, and its runs; a repository not on
  GitHub says "Local only") and a **Pull requests** page (from runs, or
  all open; grouped by what they wait on).
- **An issue's page** shows "Done when" as GitHub's task list, then the
  GitHub thread (comments and events). Its first tab is "On GitHub",
  beside its runs' tabs. Its panel links to GitHub and lists what it
  blocks, its sub-issues and what was found while working on it. Priority
  is a row of P0–P4 marks. In review, the issue leads with its set of
  pull requests: checks, review and Merge for each, "Merge both" once
  every one is green.
- **New issue** is a page: the repository first, then title,
  description, "Done when", type, priority, what blocks it and the epic
  it is part of. "Create on GitHub", or "Create and start a run".
- **Close** asks completed or not planned, as GitHub does, and posts the
  reason as a comment. **Block** waits on an issue of any of the
  project's repositories, or on something outside heiko.
- **The new run's issue picker** lists "No issue" and the ready issues,
  and takes a pasted link to an issue of one of the project's
  repositories; a link to any other repository is refused. "Save for
  later" names the repository.
- **The inbox** lists **every open issue assigned to the person** on
  GitHub, in the project's repositories, as one item, in place of 0075's
  issues ready to pick up. A run's proposal to close its issue shows the
  comment it will post. A queued change that GitHub overtook is an item
  of its own (above).
- **The graph** draws sub-issues, "blocked by" and "found while working
  on" across the project's repositories.
- **With no issues to show:** a project with no repository on GitHub
  offers to publish one or add one; signed out of GitHub, the Issues
  page shows the device code; when GitHub cannot be reached, the board
  shows the mirror as of its last answer and how many changes wait.
- **The phone** has the board by column and an issue opened on its
  GitHub thread, with a comment box.

## Consequences

- The person's issues are where their teammates are. An issue filed by
  a run is one they can assign, discuss and close on GitHub, and one
  filed on GitHub is one a run can pick up.
- heiko-issues needs the network and GitHub's rate limit. One query a
  repository a minute, most answered `304` or empty, uses little of it.
- Teammates on GitHub see open or closed, not In progress or In review.
  A pull request linked to the issue says the rest on GitHub.
- A project without GitHub has no issues. To keep issues it needs a
  repository on GitHub.
- Changes do not wait for GitHub: they show at once and go out in
  order. While GitHub cannot be reached they stay in the outbox, the
  phone's queued edits (`offline = "queue"`) join it, and a field changed
  on both sides asks the person.
- Any plugin can use GitHub through `heiko.github` without a secret of
  its own. Webhooks, when heiko has somewhere to receive them, would be
  a second way into the same mirror.

## Testing

- `heiko.github`'s pure helpers get cases and properties, like the rest
  of the standard part, the task list's round trip among them.
- heiko-issues' lifecycle model (`tests/lifecycle.luau`) gains GitHub as
  a second writer: an issue edited, closed or reopened on GitHub between
  steps, GitHub out of reach for a while, and a request that fails
  halfway. Its laws: the outbox is sent in order; no field GitHub
  changed is overwritten without the person; every queued change is
  sent, held as an inbox item, or refused with a reason. Each bug it
  finds is pinned by a plain test.
- heiko-issues' tests run on the shared fake GitHub. One test in
  `heiko-built-in-tests` sends a request through the host and checks that
  the token went only to GitHub.
