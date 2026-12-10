# 0078: Always-on project megamerge workspace

- Status: proposed. Expands
  [0076](0076-projects-own-runs-and-workspaces.md) (project-owned
  workspaces) and
  [0077](0077-pr-centric-multi-repo-landing-and-issues.md) (PR-centric
  multi-repo landing); follows
  [0024](0024-landings-queue-while-the-parent-works.md) for queuing
  writes into an active run; keeps local `main` read-only and
  independent per-run pull requests unchanged.
- Date: 2026-12-10
- Reference: Benjamin Tan,
  [_A Better Merge Workflow with Jujutsu_](https://ofcr.se/jujutsu-merge-workflow)
  (Austin Seipp's megamerge strategy).

## Context

ADR 0076 gave every run uniform multi-repository workspaces under
`<runs>/<ws-name>/<repo-name>/`, and ADR 0077 made each repository's
local `main` a read-only mirror of `origin/<default-branch>` so every
top-level (`Root`) run ships as its own independent pull request.

That isolation is essential for concurrent agent execution and clean
code review, but it leaves a day-to-day gap: when a project has several
`Root` runs in flight (for example, a backend change in review, a UI
feature in progress, and a bugfix being iterated on), each run lives in
a separate directory. The person cannot run, build, or test the combined
application across all active work without manually merging branches or
waiting for pull requests to merge on GitHub, and making a quick fix
while testing forces switching directories and manually moving diffs.

Because heiko's VCS layer is built directly on `jj-lib` (Jujutsu),
multi-parent merge commits, stable change IDs, automatic descendant
rebasing, and first-class conflicts are native primitives. Maintaining
an always-on **megamerge** commit per project gives the person one
unified working tree over all active and in-review work while keeping
every pull request cleanly isolated.

## Decision

### 1. One always-on megamerge workspace per project

Every project with 1 or more repositories maintains a dedicated,
heiko-managed **project megamerge workspace**:

```text
<data>/projects/<project-id>/workspace/<repo-name>/
```

- **Uniform layout:** mirrors ADR 0076's `<repo-name>/` subdirectory
  layout (even for 1-repository projects) and reuses ADR 0061's
  block-sharing / reflink provisioning where supported. 0-repository
  projects have no megamerge jj workspaces.
- **Heiko-managed, never external:** the megamerge workspace always
  lives under heiko's data directory. If the user added a local
  repository checkout to a project, heiko never mutates or rewrites
  that external checkout's working tree.
- **Commit graph per repository:**

```text
          [ Project Megamerge Workspace ]
          @  (user's working copy on top of M; empty unless edited)
          │
          M  (always-on multi-parent merge commit — never pushed)
       ╱  │  ╲
  run-A run-B run-C   (committed heads of isolated Root runs → PRs)
       ╲  │  ╱
         main         (read-only mirror of origin/<default-branch>)
```

- **`M` and `@` are strictly local:** `M` is tracked by stable change ID
  in project state (never pushed to any remote and never an ancestor of
  any pushed PR bookmark). Local `main` remains read-only per ADR 0077.
- **Default human working tree:** project-level actions meant for the
  person — built-in terminal, "Open in editor", local dev servers, and
  whole-app test runs — default to
  `<data>/projects/<project-id>/workspace/`.

### 2. Membership lifecycle (which runs are parents of `M`)

- **Included by default:** every top-level (`Root`) run in
  `In progress` or `In review` state is automatically a parent of `M`
  across the project's repositories.
- **Committed heads only (`run@-`):** `M` merges only each included
  `Root` run's **committed** head, never its uncommitted working-copy
  WIP (`run@`). Per ADR 0014, agents commit at reviewer boundaries via
  `vcs_commit` (and at run end), so merging committed heads keeps `M`
  clean, buildable, and free of half-written mid-turn edits.
- **Excluded automatically:**
  - `Fork` and `Subagent` runs are **not** direct parents of `M`. Forks
    are competing attempts or sub-tasks that fold into their parent
    `Root` run (ADR 0076/0077); once landed, `M` picks up their commits
    through the parent.
  - Finished runs (`Ending::Merged`, closed, or abandoned) are removed
    from `M`'s parents automatically.
- **Per-run include / mute toggle:** the person can mute (exclude) any
  `Root` run from `M` — for example, an experimental spike or a
  temporarily broken branch — and unmute it later. Muting affects only
  `M`'s parent list; the run's own workspace, conversation, and pull
  requests continue untouched.
- **Minimal parent set per repository:** if an included `Root` run has
  no commits ahead of `main` in repository `R`, `R`'s `M` omits that
  redundant parent. When 0 included runs have commits in `R`, `M`'s sole
  parent is `main`.

### 3. Keeping `M` live without breaking parallel runs

- **Agent runs stay isolated:** each `Root` run continues to execute in
  its own `<runs>/<ws-name>/<repo-name>/` workspace. Agents never write
  into the megamerge workspace during normal turns, preventing file-edit
  races and build-output collisions between concurrent runs.
- **In-place rebase of `M` (not recreate):** when the parent set
  changes (e.g. `run-A` advances to `run-A'`), heiko **rebases `M` in
  place** onto the new parent list via `jj-lib` rather than abandoning
  `M` and creating a fresh empty merge commit. Because `M` stores the
  diff from its parents' auto-merged tree to any conflict resolution
  recorded in `M`, rebasing in place preserves user conflict resolutions
  across unrelated parent updates. When a parent drops (via merge or
  mute) and the remaining parents merge cleanly with no conflicts, stale
  resolution diffs in `M` are pruned back to the clean auto-merge.
- **Automatic refresh triggers:** heiko refreshes `M` and updates the
  megamerge working copy whenever:
  1. An included `Root` run records a commit (`vcs_commit`), finishes a
     run with newly committed work, or receives a landed `Fork`.
  2. A `Root` run is created, muted, unmuted, merged, or closed.
  3. `origin/<default-branch>` is fetched and `main` advances.
- **Preserving local edits in `@`:** before updating `M`, `jj-lib`
  snapshots the megamerge workspace's `@`. Rebasing `M` automatically
  rebases `@` onto the updated `M` and refreshes the working tree, so
  uncommitted user edits in the megamerge workspace are never clobbered.
- **Serialized, coalesced refreshes:** megamerge updates are serialized
  per project. If multiple parallel runs commit within the same window,
  pending refreshes coalesce into a single `M` rewrite per repository.
  When the effective parent list has not changed, refresh is a strict
  no-op (identical commit IDs, zero disk churn).

### 4. First-class megamerge operations

The core operations from the Jujutsu megamerge workflow become explicit
project-level actions in `heiko-vcs-host` and the UI:

1. **Rebase all arms onto `main`:** fetches `origin/<default-branch>`
   across project repositories and rebases all included run stacks
   (`roots(main..M)`) onto the new `main`, updating `M` and `@` in one
   step. Open PR branches are only force-pushed when the person confirms
   or runs the existing PR-sync flow.
2. **Route edits to a run ("Move to run"):** squashes changes from the
   megamerge's `@` (entire diff or selected paths) into a chosen
   included `Root` run's head commit (`squash --from @ --into <run>`),
   refreshing both that run's workspace and `M`.
   - **Queuing while active (ADR 0024):** if the target `Root` run is
     currently mid-turn, the routed patch is **queued** rather than
     mutating the run's workspace underneath active file tools. Once the
     turn ends, heiko applies the patch to the target run, refreshes
     `M`, and notifies the run on its next turn about the changes that
     landed from the megamerge.
3. **Extract edits to a new run ("Start run from edits"):** takes
   changes in `@`, rebases them onto `main` as a fresh `Root` run
   workspace (with zero sibling commits as ancestors), and adds that new
   run as a parent of `M` — letting drive-by fixes discovered while
   testing the integrated app become their own clean PR without context
   switching.

### 5. Non-blocking conflict handling in `M`

Because Jujutsu stores conflicts as first-class tree states inside
commits, a conflict between two sibling runs (`run-A` and `run-B`)
inside `M` **never blocks** either run:

- Both `run-A` and `run-B` can continue executing turns, committing,
  running tests in their own workspaces, and shipping their pull
  requests normally.
- When `M` enters a conflicted state, heiko records the conflicted
  paths and participating runs and surfaces a non-blocking
  **Integration conflict** notice in the Workspace view and Inbox.
- The person has three ways to handle it:
  1. **Resolve in `M` (manual):** edit the conflicted files in the
     megamerge workspace and fold the resolution into `M` (leaving `@`
     clean). The resolution lives strictly inside `M`, survives
     unrelated commits on either parent via in-place rebase, and never
     leaks into `run-A`'s or `run-B`'s pull request.
  2. **Resolve with agent:** trigger a dedicated, integration-scoped
     resolution action that resolves conflicts in `M` (explicitly
     prevented from modifying or pushing individual run branches).
  3. **Mute a parent:** temporarily exclude one of the conflicting runs
     from `M` until the other merges.
- Once one conflicting run merges on GitHub and `main` advances, `M`
  drops the merged parent; the remaining run resolves the real conflict
  against `origin/main` through ADR 0077's normal replay-and-push flow.

### 6. Dedicated Workspace view in the UI

The megamerge is a first-class **Workspace** (Integration) view on the
project, rather than hidden plumbing:

- **Live integration graph:** shows `main` → included/muted `Root` runs
  (with commit counts, PR status, and per-run mute toggles) → `M`
  (conflict status) → `@` (local edits).
- **Local `@` diff & routing controls:** inspect uncommitted edits in
  the megamerge workspace with direct actions for **Move to run**,
  **Start run from edits**, **Rebase all onto `main`**, and **Discard**.
- **Conflict panel:** lists conflicted paths in `M` alongside the
  participating runs, with **Resolve with agent**, **Open in editor**,
  and quick **Mute** buttons.
- **Default terminal / editor target:** opening a project terminal or
  external editor lands directly in
  `<data>/projects/<project-id>/workspace/`.

### 7. Orthogonal to PR-centric shipping (ADR 0077)

- Shipping a `Root` run is unchanged: heiko replays only that run's own
  stack (`main..run-head`) onto `origin/<default-branch>` and pushes
  `heiko/<issue-or-slug>`.
- When all pull requests of a run are merged (`Ending::Merged`), heiko
  fetches `origin/<default-branch>`, removes the run from `M`'s parent
  list, forgets the run's workspace, and refreshes `M`.

## Verification and Models

Because the megamerge sits underneath every project's daily editing and
testing loop, correctness is not enough — state transitions must never
lose local edits, corrupt a PR, or feel surprising. Implementation must
ship with three test layers:

### Layer 1: `hegel` state-machine model over real `jj-lib` repos

A property-based `hegel` state-machine test driving random operation
sequences against both a lightweight reference model and real `jj-lib`
repositories (covering both 1-repo and 2-repo projects):

- **Operations:** `StartRootRun`, `RunCommit`, `RunUncommittedEdit`,
  `ForkAndLand`, `MuteRun`, `UnmuteRun`, `UserEditInMegamerge`,
  `RouteToRun`, `ExtractToNewRun`, `ResolveConflictInM`,
  `FetchAdvanceMain`, `RebaseAllOntoMain`, `MergeRunOnOrigin`,
  `CloseRun`.
- **Invariants asserted after every step:**
  1. **PR purity:** `M` is never an ancestor of any `Root` run; each
     run's commit graph and tree are byte-for-byte identical to running
     without `M` (except when explicitly targeted by `RouteToRun`).
  2. **Committed-only visibility:** `RunUncommittedEdit` never alters
     `M` or the megamerge working tree until committed.
  3. **Read-only `main`:** `main` only ever moves on `FetchAdvanceMain`.
  4. **Zero lost user edits:** non-conflicting edits in `@` survive any
     sequence of `RunCommit`, `ForkAndLand`, `MuteRun`, `UnmuteRun`,
     `FetchAdvanceMain`, `RebaseAllOntoMain`, `MergeRunOnOrigin`, and
     `CloseRun`.
  5. **Resolution survival:** a conflict resolution recorded in `M`
     survives unrelated commits on either conflicting parent (proving
     in-place rebase rather than recreate).
  6. **Idempotency:** consecutive `refresh_megamerge` calls are strict
     no-ops (same commit IDs for `M` and `@`, zero disk churn).
  7. **Non-blocking conflicts:** a conflicted `M` never causes
     `vcs_commit`, `vcs_diff`, or PR replay/shipping on any `Root` run
     to fail.
  8. **Multi-repo consistency:** in a 2-repo project, `M` in repo A and
     repo B agree on the included run set, and untouched repos keep a
     minimal parent list (`[main]`).

### Layer 2: Concurrency, coalescing, and routing-queue model

A deterministic concurrency model testing interleaved events:

- Rapid bursts of `RunCommit`, `Mute`/`Unmute`, and `Fetch` across
  parallel runs coalesce cleanly without stale working-copy errors or
  dropped updates.
- `RouteToRun` issued while the target `Root` run is mid-turn queues
  cleanly, leaves the active run's working copy untouched during its
  turn, applies atomically on `TurnEnd`, notifies the run, and refreshes
  `M`.
- Cancelling or closing a target run while a routed edit is queued
  preserves the edit in `@` (never silently dropped).

### Layer 3: Golden "feel" end-to-end scenarios

Five deterministic plain `#[test]` integration scenarios pinning the
core human workflows from `ofcr.se/jujutsu-merge-workflow`:

1. **Parallel integration:** two `Root` runs commit to different files →
   megamerge workspace immediately reflects both and builds cleanly.
2. **Drive-by fix (`Move to run`):** user edits a file in megamerge →
   routes it to `run-A` → `run-A`'s workspace and PR diff gain the fix,
   `@` returns to empty, `run-B` is untouched.
3. **Extract to new PR (`Start run from edits`):** user edits in
   megamerge → extracts to new `Root` run → new run branches cleanly
   off `main` with zero sibling commits, and joins `M`.
4. **Sibling conflict lifecycle:** `run-A` and `run-B` edit the same
   line → `M` reports conflict while both runs remain green → user
   resolves in `M` → `run-A` commits to another file and `M` stays
   resolved → `run-A` merges on origin → `M` drops `run-A` cleanly.
5. **One-click rebase all:** `origin/main` advances → `Rebase all onto
   main` slides all included arms, `M`, and local `@` edits cleanly onto
   the new `main`.

UI verification (Slice 4) captures and inspects real screenshots of the
Workspace view via headless sway (`scripts/readme-screenshots.sh`) in
clean, edited-`@`, and conflicted-`M` states.

## Consequences

- **One place to run and test everything:** the person can keep a dev
  server, test watcher, or editor pointed at
  `<data>/projects/<project-id>/workspace/` and continuously experience
  all active and in-review runs working together.
- **Earlier integration signal:** cross-run API mismatches, schema
  collisions, and textual conflicts surface immediately in `M` while
  both runs are still active, rather than after the first PR merges.
- **Clean PRs without context switching:** drive-by fixes discovered in
  the integrated tree route cleanly into an existing run or extract into
  a new PR without ever polluting sibling branches.
- **Safe by construction:** external local checkouts are never touched,
  parallel agent workspaces remain isolated, committed-only merging
  avoids mid-turn noise, and `M` conflicts never stall individual runs.
- **Trade-offs:**
  - Each project repository carries one additional jj workspace on disk
    (mitigated by ADR 0061 reflink block-sharing).
  - Conflict resolutions stored in `M` are local integration glue: they
    keep the megamerge buildable while both PRs are open, and are
    naturally superseded when the first PR merges and the second PR
    rebases onto `origin/main`.

## Implementation slices

1. **Slice 1 — Megamerge primitives in `heiko-vcs-host` + Layer 1 `hegel` model:**
   Add project megamerge workspace lifecycle (`open`/`ensure` under
   `<data>/projects/<project-id>/workspace/<repo>/`), committed-head
   parent computation, in-place `M` rebase + `@` rebase via `jj-lib`,
   snapshot-safe working-copy updates, conflict inspection, and the
   Layer 1 `hegel` state-machine test suite.
2. **Slice 2 — Membership state, refresh queue & Layer 2 concurrency model:**
   Persist per-project megamerge change IDs and per-run `muted` flags;
   wire serialized, coalesced refreshes onto `vcs_commit`, fork landing,
   run merge/close, `main` fetch, and mute/unmute events; land Layer 2
   concurrency and queuing tests.
3. **Slice 3 — Megamerge routing, rebase actions & Layer 3 golden scenarios:**
   Implement `rebase_all_onto_main`, queued `route_changes_to_run`
   (ADR 0024 semantics), `extract_to_new_run`, and scoped
   `resolve_in_megamerge`; land all five Layer 3 golden integration
   scenarios.
4. **Slice 4 — Dedicated Workspace UI, Terminal & Inbox integration:**
   Build the project **Workspace** view (live graph, `@` diff, mute
   toggles, conflict panel, routing and rebase actions), default project
   terminal / "Open in editor" to the megamerge workspace, wire Inbox
   conflict notices, and verify visually via headless sway screenshots.
