# 0088: Land, ship, merge

- Status: accepted. Not built yet. Amends
  [0077](0077-pr-centric-multi-repo-landing-and-issues.md) (§3, merging
  and clean-up; §4, how a merge moves an issue) and the last of
  [0076](0076-projects-own-runs-and-workspaces.md) §4 (a top-level run
  lands onto `main`, already gone with 0077). Follows
  [0087](0087-issues-are-github-issues.md) (issues are GitHub issues),
  [0078](0078-always-on-project-megamerge-workspace.md) (the megamerge)
  and [0082](0082-review-and-ship-binds-validation-to-a-revision.md)
  (validation bound to a revision).
- Date: 2026-12-13

## Context

"Land" has meant three things. ADR 0009 used it for a child run
bringing its changes back to its parent, and the code still does
(`Host::land`, `Onto::Run(parent)`). ADR 0076 also had a top-level run
land onto `main`. ADR 0077 stopped that, but called opening pull
requests "PR-centric landing", and the screens still say "Ready to land"
for a top-level run whose pull requests are open.

ADR 0087 then made a project's issues GitHub issues. Two of 0077's rules
no longer hold:

- A pull request that says `Closes #12` closes heiko's issue, because
  heiko's issue is GitHub's. 0077 has merging only _propose_ Done while
  criteria or children remain open; GitHub would close it anyway.
- A teammate can merge a run's pull request on github.com. heiko learns
  of merges only by polling the runs it shipped
  (`refresh_pull_requests`, `watch_checks`), one loop a run.

## Decision

### Three moves, three words

- **Land**: a fork or a sub-agent brings its commits back into its
  parent run, in the parent's workspaces, across every repository it
  touched, all or nothing, queued while the parent works (0024, 0034,
  0076 §4). Landing happens inside heiko only: it never pushes, never
  touches `main` and never touches GitHub. A top-level run never lands.
- **Ship**: a top-level run pushes `heiko/<issue-or-slug>` in each
  GitHub repository it touched and opens its pull request set, or
  pushes later commits to it (0077 §2, 0082). In a repository that is
  not on GitHub, shipping sets the bookmark `ship/<issue-or-slug>`.
- **Merge**: the pull request set merges, from heiko (guarded by each
  branch's head, 0082) or on GitHub, by anyone.

The megamerge (0078) keeps every live top-level run on top of `main`.
What a child lands shows there through its parent; what merges leaves
it when `main` moves.

The screens say these words and no others. A child's ready mark reads
"Ready to land" and its action "Land in `<parent>`". A top-level run's
reads "Ready to ship", then, with its set open, "In review" or "Ready
to merge". Names on the wire and in the code (`Land`, `Onto`,
`LandingRecord`) stay as they are; only what the person reads changes.

### A pull request closes its issue only when it finishes it

When a run's set is opened, and each time a push updates it, heiko
writes one line for the run's issue into the pull request of the
issue's own repository:

- `Closes #12` when every "Done when" line of the issue is checked and
  none of its sub-issues is open;
- `Part of #12` otherwise.

The pull requests in the set's other repositories say
`Part of owner/repo#12`. heiko rewrites only this line and the sibling
links it already writes (0077 §2): the rest of the description stays as
0082 says.

When the whole set has merged:

- with `Closes`, GitHub closes the issue and the mirror moves it to
  Done (0087);
- with `Part of`, the run proposes Done, as a move the person confirms
  in the inbox; confirming closes the issue on GitHub as completed.

A repository that is not on GitHub has nothing to merge: its ship
bookmark is shown beside the set, and the issue does not wait on it.

### heiko learns of merges from GitHub

Merged is what GitHub says, wherever the merge happened. The mirror's
query of each GitHub repository (0087) also reads the pull requests
whose branch starts with `heiko/` and that changed since it last asked:
their state, head, checks on that head, and review. heiko-issues hands
what it read to the host (`heiko.cmd.ship.seen`), which updates each
run's set as `refresh_pull_requests` does today, keeping 0082's
revisions: checks count only for the head they ran on.

- A set all merged ends its run (`Ending::Merged`) and cleans up as 0077
  §3 and 0078 §7 say, whether it merged in heiko or on GitHub.
- The per-run polling loop (`watch_checks`) goes. heiko still reads a
  set directly once after its own push or merge, so the screen does not
  wait for the next minute.
- A run with no issue ships and merges the same way: its pull requests
  are found by their branch, not by an issue.

### Shipping needs GitHub

Issue changes wait in the outbox when GitHub cannot be reached (0087).
Shipping does not: a push cannot wait for later with the run moving on
under it. While GitHub cannot be reached, Ship and Merge are off and
say why; landing a child, which is local, goes on.

## Consequences

- One word, one move. "Land" is local and always between a run and its
  parent; GitHub is only ever reached by shipping and merging.
- An issue is closed by GitHub only by a pull request that finished it;
  partial work never closes it behind the person's back.
- A merge on github.com ends the run and moves the issue like one in
  heiko. One query a repository a minute replaces a polling loop for
  each shipped run.
- A project that mixes GitHub and local-only repositories still ships
  to both (pull requests and the bookmark), but its issues, all on
  GitHub, close only through the GitHub repositories' pull requests.

## Testing

- The ship model (a hegel state machine) holds a set of pull requests
  across repositories whose state GitHub reports in any order: merged
  in heiko or on GitHub, one merged and one still open, a push between
  two reports, checks reported for an old head. Its laws: a run ends
  Merged exactly when every pull request of its set has merged; a merge
  is offered only on current, passed checks (0082); the closing line is
  `Closes` exactly when the issue is finished at the last push. Each
  bug it finds is pinned by a plain test.
- heiko-issues' tests read pull requests from the shared fake GitHub and
  check what `ship.seen` is given.
- The screens' words: a test over the drawn trees finds no "land" on a
  top-level run and no "ship" on a child.
