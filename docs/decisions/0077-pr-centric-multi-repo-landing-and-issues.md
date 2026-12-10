# 0077: PR-centric multi-repo landing and issue-tracked workflows

- Status: accepted. Supersedes the local-trunk landing of
  [0009](0009-child-runs-land-on-their-parent.md),
  [0014](0014-the-model-commits-and-runs-land-as-stacked-diffs.md), and
  the trunk-landing rule of
  [0076](0076-projects-own-runs-and-workspaces.md); expands
  [0023](0023-main-pushes-with-git-chat-prs-replay-onto-origin.md),
  [0048](0048-a-todo-plugin-like-beads.md), and
  [0075](0075-projects-an-inbox-issues-and-runs.md).
- Date: 2026-12-03

## Context

ADR 0076 made the **project** (with 0, 1, or N repositories) the sole
owner of runs, issues, inbox, and workspaces, mounting all project
repositories side-by-side under `<runs>/<ws-name>/<repo-name>/`.

Landing, however, still carried two competing single-repository models:

1. **Local `main` mutation (`Onto::Trunk` + `unpushed` + `Push`):**
   Landing a top-level run restacked its commits onto the local `main`
   bookmark inside heiko's clone, leaving `"N changes on main are not
   pushed"` until pushed directly to `origin/main`. Direct pushes to
   `main` bypass GitHub branch protection, CI checks, and code review,
   and cannot coordinate reviews across multiple repositories.
2. **Bolted-on single-repository pull requests:** `prepare_pull_request`
   and `create_pull_request` operated on a single repository per run,
   sat beside local landing as a separate feature, did not cross-link
   sibling repositories, and were not tracked by `heiko-issues`.

## Decision

### 1. Local `main` is never mutated

heiko never commits to, restacks onto, or advances a repository's local
`main` bookmark from a run or landing. Local `main` is a read-only
mirror of `origin/<default-branch>` that advances only when fetched from
the forge.

The `"N changes on main are not pushed"` state and direct `Push to main`
actions are removed from the host, inbox, inspector, and repositories
screen.

### 2. Unified multi-repo shipping

Shipping a run's work acts uniformly across every repository of the
project that the run modified (skipping untouched repositories):

- **Top-level (`Root`) runs on GitHub-backed repositories:**
  1. Fetch `origin/<default-branch>` in every touched GitHub repository
     and verify clean replay across all touched repositories before
     pushing any branch.
  2. Compose a pull request per touched repository via `heiko.pr-draft`,
     sharing branch name `heiko/<issue-or-slug>`, injecting any linked
     `Closes owner/repo#N` references for that repository, and
     cross-linking sibling pull requests in the multi-repo batch once
     opened.
  3. Push each branch and open the pull requests on GitHub.
- **Top-level (`Root`) runs on local-only repositories (no forge
  remote):** create or advance a local bookmark `ship/<issue-or-slug>`
  at the run's head without touching `main`.
- **Stacked (`Fork`) runs:** fold commits back into their parent run
  across all touched repositories (`Onto::Run(parent)`). If the parent
  run already has open pull requests, replay and push the newly folded
  commits to the parent's pull request branches.

### 3. Live `In review` runs, CI/review sync, and merging

Opening pull requests transitions a run into **In review** rather than
closing it immediately:

- **Resumable iteration:** the run stays open for follow-up turns (to
  address review feedback or failing CI). Each completed turn replays
  and pushes new commits to the run's open pull request branches.
- **Forge sync into Inbox:** `heiko-github` polls open pull requests for
  state (`open`, `draft`, `merged`, `closed`), check runs (`running`,
  `passed`, `failed`, `none`), mergeability, and review decisions
  (`none`, `pending`, `approved`, `changes_requested`). Failing checks,
  requested changes, and ready-to-merge pull request sets surface in the
  project's **Inbox**.
- **Merge & auto-cleanup:** the person can merge a green pull request
  set directly from heiko (guarded by expected head SHA) or on GitHub.
  Once all pull requests in the run's set are merged, heiko fetches
  `origin/<default-branch>` in each repository, marks the run
  `Ending::Merged`, forgets its VCS workspaces, and removes
  `<data>/runs/<ws-name>`.

### 4. Project Issues track PR sets and link GitHub Issues

`heiko-issues` coordinates work across all repositories of a project:

- **Board columns:** `Ready` → `In progress` → `In review` → `Done`
  (plus `Blocked`), replacing `To land` with `In review`.
- **Tracked PR sets:** shipping a run attaches its pull requests
  (`owner/repo#number`, URL, state, checks, review decision) to the
  run's issue and moves the issue to `In review`. Merging all pull
  requests transitions (or proposes moving, when criteria/children
  remain) the issue to `Done`.
- **Optional GitHub Issue linking:** issues can link external GitHub
  Issues (`owner/repo#number`), displaying them on the issue page and
  emitting `Closes owner/repo#number` in pull requests targeting that
  repository.

## Consequences

- **One way to land:** shipping pull requests _is_ landing for
  GitHub-backed repositories; local `main` stays clean and always
  matches `origin/main`.
- **Multi-repo native:** a single issue and run can span backend,
  frontend, and infra repositories, opening cross-linked pull requests,
  updating them together on follow-up turns, and closing together when
  merged.
- **Clean break:** per repository policy, schemas, plugin stores, and UI
  views update in place without legacy local-trunk shims.
