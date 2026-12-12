# 0082: Review & ship, with validation bound to a revision

- Status: accepted. Builds on
  [0077](0077-pr-centric-multi-repo-landing-and-issues.md) (PR-centric
  landing), [0075](0075-projects-an-inbox-issues-and-runs.md),
  [0057](0057-the-interface-is-flat-and-printed.md) and
  [0045](0045-everything-is-a-plugin.md) (UI state is data).
- Date: 2026-12-11

## Context

ADR 0077 made shipping a run open a pull request set, keep pushing later
turns to it, poll its checks and review, and merge it guarded by each
branch's head. The host does all of that (`prepare_pull_request`,
`ship_pull_requests`, `push_later_commits`, `refresh_pull_requests`,
`merge_pull_requests`). The interface did not: the pull request screen
could only be reached by typing its route, never wrote a draft
(`PreparePullRequest` was never sent), had no way to merge
(`MergePullRequest` was never sent), and would send `CreatePullRequest`
again on every press.

Its validation was also unbound. "14 tests passed" came from the run's
answer when the draft was written, and "Checks: passed" from the last
poll, and neither said what they ran on. After a later turn pushed a
new head, the old green kept showing until the next poll, so the screen
could read ready to merge on a revision nobody had checked.

## Decision

### One screen from a finished run to its merge

`Route::PullRequest` is the run's **Review & ship** screen. A top-level
run that stopped (or any run with a pull request set) shows a
`Review & ship` link under its title, with its stage beside it. The
screen walks four steps, Review / Open / Checks / Merge, with one main
action at a time:

| Stage                                        | Main action                         |
| -------------------------------------------- | ----------------------------------- |
| Ready for review (finished, nothing written) | Write pull request                  |
| Draft (written, matches the run)             | Open pull request (and Write again) |
| Draft out of date (the run committed after)  | Write again                         |
| In review (open, something left)             | none: the blockers say what         |
| Ready to merge                               | Merge                               |
| Writing, Opening, Merging                    | none: waiting on the host           |
| Merged, Closed                               | none                                |

The stage and everything on the screen come from one function,
`heiko_ui_state::ship::review_ship`, of the run (its status and heads),
its `PullRequest`, and this device's `ShipFlow`.

### A request is sent once per answer

`ShipFlows::request` is the only way the screen asks the host for a
step. It sends only what the stage offers and records the request as
pending, which hides the actions until the host answers: a draft or a
failure answers writing; an opened (or failed) set answers opening (the
set is reported while its branches go up, which does not); merging is
answered only by `PullRequestMerged` or the new `HostUpdate::ShipFailed`,
since polls go on meanwhile. The flow is device-local UI state, plain
serializable data in `HeadlessWorkspace::ship`.

### Validation is bound to the revision it ran on

Each repository entry of a set carries `Revisions`: the run's commit it
carries (`revision`), the branch head on the forge (`pushed`), the run's
commit its tests passed on (`tests_on`), and the head the forge last
reported checks for (`checks_on`). The run's own newest commit per
repository travels as `RunView::heads`, sent as `HostUpdate::RunHeads`
whenever the run commits.

- Tests are current while `tests_on` is the run's head there.
- Checks are current while `checks_on` is the branch's `pushed` head. A
  push moves `pushed` and leaves `checks_on`, so the old result reads
  `stale, now <sha>` until the forge reports for the new head.
- An entry whose `revision` is not the run's head is behind: the run has
  commits the pull request does not carry.

Merge is offered only when the set is ready on the forge (ADR 0077's
`ready_to_merge`), the run is not working, no entry is behind, and every
open entry's checks are current and passed (or the repository runs
none). Stale tests are shown but do not block: once a set is open its
description is not written again, and the forge's checks are what vouch
for the pushed head.

## Consequences

- The whole ADR 0077 flow is reachable and drivable from the interface,
  on the desktop and on a phone, from the same state.
- A green result never vouches for a revision it did not run on.
- New wire additions only: `HostUpdate::RunHeads`, `HostUpdate::ShipFailed`,
  `RunView::heads`, `Revisions` on pull requests, and `tests_on` /
  `checks_on` on the host's stored records. No names change.
- Not done here: inbox items for sets ready to merge or needing
  attention, and editing a draft's title or body before opening.
