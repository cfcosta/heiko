# 0078: Always-on project megamerge workspace

- Status: proposed. Expands
  [0076](0076-projects-own-runs-and-workspaces.md) (project-owned
  workspaces) and
  [0077](0077-pr-centric-multi-repo-landing-and-issues.md) (PR-centric
  multi-repo landing); follows
  [0024](0024-landings-queue-while-the-parent-works.md) for queuing
  writes into an active run,
  [0045](0045-ui-state-is-data.md) for pure serializable UI state, and
  [0057](0057-the-interface-is-flat-and-printed.md) for the Flat
  Printed visual language; keeps local `main` read-only and independent
  per-run pull requests unchanged.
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
- **Per-run include / exclude toggle:** the person can exclude (mute)
  any `Root` run from `M` — for example, an experimental spike or a
  temporarily broken branch — and re-include it later. Excluding
  affects only `M`'s parent list; the run's own workspace, conversation,
  and pull requests continue untouched.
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
  exclude) and the remaining parents merge cleanly with no conflicts,
  stale resolution diffs in `M` are pruned back to the clean auto-merge.
- **Automatic refresh triggers:** heiko refreshes `M` and updates the
  megamerge working copy whenever:
  1. An included `Root` run records a commit (`vcs_commit`), finishes a
     run with newly committed work, or receives a landed `Fork`.
  2. A `Root` run is created, excluded, re-included, merged, or closed.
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

1. **Update from `main` (rebase all arms):** fetches
   `origin/<default-branch>` across project repositories and rebases all
   included run stacks (`roots(main..M)`) onto the new `main`, updating
   `M` and `@` in one step. Open PR branches are only force-pushed when
   the person confirms or runs the existing PR-sync flow.
2. **Move to run (whole-workspace routing):** moves **all** of "Your
   changes" (`@`) across touched repositories into a chosen included
   `Root` run's head commit (`squash --from @ --into <run>`), refreshing
   both that run's workspace and `M`. Routing is whole-workspace only —
   no per-file or per-hunk picker chrome — keeping the interaction fast
   and unambiguous.
   - **All-or-nothing across repos:** in a multi-repo project, every
     touched repository is conflict-checked before applying; if any repo
     would conflict, none is mutated and the edits stay safely in `@`.
   - **Queuing while active (ADR 0024):** if the target `Root` run is
     currently mid-turn, the routed patch is **queued** rather than
     mutating the run's workspace underneath active file tools (and can
     be cancelled before the turn ends). Once the turn finishes, heiko
     checks cleanly and applies the patch, refreshes `M`, and informs
     the run on its next turn.
   - **Collision on queued apply:** if the target run edited the same
     lines during its turn so applying the queued patch would conflict,
     heiko **does not** inject a conflict into the agent's branch; it
     returns the edits cleanly to "Your changes" (`@`) and notifies the
     person. Likewise, if the target run is cancelled or closed while
     queued, the edits remain in `@`.
3. **Start new run (extract `@`):** takes all of "Your changes" (`@`),
   rebases them onto `main` as a fresh `Root` run workspace (with zero
   sibling commits as ancestors), and adds that new run as a parent of
   `M` — letting drive-by fixes discovered while testing the integrated
   app become their own clean PR without context switching.

### 5. Non-blocking conflict handling in `M`

Because Jujutsu stores conflicts as first-class tree states inside
commits, a conflict between two sibling runs (`run-A` and `run-B`)
inside `M` **never blocks** either run:

- Both `run-A` and `run-B` can continue executing turns, committing,
  running tests in their own workspaces, and shipping their pull
  requests normally.
- When `M` enters a conflicted state, heiko records the conflicted
  paths and participating runs and surfaces a non-blocking
  **Workspace conflict** notice in the Workspace view and Inbox.
- The person has three ways to handle it:
  1. **Resolve in `M` (manual):** edit the conflicted files in the
     megamerge workspace and fold the resolution into `M` (leaving `@`
     clean). The resolution lives strictly inside `M`, survives
     unrelated commits on either parent via in-place rebase, and never
     leaks into `run-A`'s or `run-B`'s pull request.
  2. **Resolve with agent:** trigger a dedicated, integration-scoped
     resolution action that resolves conflicts in `M` (explicitly
     prevented from modifying or pushing individual run branches).
  3. **Exclude a run:** one click removes one conflicting run from `M`
     so the workspace is immediately buildable again until the other
     merges.
- Once one conflicting run merges on GitHub and `main` advances, `M`
  drops the merged parent; the remaining run resolves the real conflict
  against `origin/main` through ADR 0077's normal replay-and-push flow.

### 6. Dedicated Workspace UI/UX (Flat Printed, ADR 0057 & ADR 0045)

The megamerge is surfaced as a top-level **Workspace** entry in the
project sidebar (beside **Issues**, **Inbox**, and **Runs**):

- **Zero VCS jargon leakage:** user-facing copy speaks strictly in the
  project domain — *Workspace*, *Your changes*, *In workspace* /
  *Excluded*, *Move to `<run>`*, *Start new run*, *Update from main*,
  *Resolve with agent* — never `jj`, `megamerge`, `squash`, `rebase`,
  `@`, `M`, or internal storage paths.
- **Motivated sidebar indicator only:** the **Workspace** sidebar row
  stays quiet when clean and shows a compact indicator only when `M` is
  conflicted (red mark) or `@` has local edits (dirty mark) — no
  perpetual telemetry pills.
- **Two-column Flat Printed layout (`1440×900`, rules not boxes;
  collapses cleanly on `heiko-remote` phone):**
  - **Header strip** (hairline rule below): RocknRoll One `Workspace`
    title, repo/sync stamp, contextual primary action (blue block, pink
    hard offset: **Resolve conflicts** when conflicted, **Move to run**
    when dirty, **Open terminal** when clean), and underlined secondary
    actions (`Open in editor`, `Update from main`).
  - **Left column — Runs in workspace (printed vertical rail):**
    - Top row: **Your changes** (`+N −M` receipt or `clean`).
    - Converging rail of active and in-review `Root` runs, each with an
      instant `[■]` / `[○]` include/exclude toggle, run title, status
      stamp (`in progress`, `in review`, `conflicted` with red rule, or
      `queued` slip with underlined `Cancel`), and commit/repo receipt.
    - Bottom anchor: `main` hairline rule with origin sync status.
  - **Right column — Priority-ordered contextual surface:**
    1. **Conflicts (highest priority, red left rule, no amber/orange
       fills):** conflicted files, colliding run pair
       (`auth-fix × ui-cards`), inline diff, and direct actions
       (**Resolve with agent**, `Open in editor`, `Exclude <run>`).
    2. **Your changes (when dirty and clean of conflicts):** file list +
       inline diff of `@`, with bottom action bar (**Move to `<run>`**
       with run picker, `Start new run`, `Discard`).
    3. **Combined diff from `main` (when clean):** unified diff of all
       included runs against `main` with per-file run attribution and
       repo/run filter.
- **Pure serializable UI state (ADR 0045):** all Workspace view state
  (selected file, active filter, target run picker, optimistic mute
  overrides, queued route status) lives in deterministic JSON state
  driven by a pure reducer so desktop and `heiko-remote` phone stay in
  lockstep.

### 7. Orthogonal to PR-centric shipping (ADR 0077)

- Shipping a `Root` run is unchanged: heiko replays only that run's own
  stack (`main..run-head`) onto `origin/<default-branch>` and pushes
  `heiko/<issue-or-slug>`.
- When all pull requests of a run are merged (`Ending::Merged`), heiko
  fetches `origin/<default-branch>`, removes the run from `M`'s parent
  list, forgets the run's workspace, and refreshes `M`.

## Verification and Models

Because the Workspace sits underneath every project's daily editing and
testing loop, both the `jj-lib` engine and the UI state machine must be
exhaustively model-tested so the workflow never loses work, never
pollutes a PR, and never reaches an impossible UI state.

### Layer 1: `hegel` VCS state-machine model (real `jj-lib` repos on disk)

A property-based `hegel` state-machine test driving random operation
sequences against a lightweight reference model and real `jj-lib`
repositories on disk (covering both 1-repo and 2-repo projects):

- **Operations:** `StartRootRun`, `RunCommit`, `RunUncommittedEdit`,
  `ForkAndLand`, `ExcludeRun`, `IncludeRun`, `UserEditInWorkspace`,
  `MoveToRun`, `StartNewRunFromEdits`, `ResolveConflictInM`,
  `FetchAdvanceMain`, `UpdateAllFromMain`, `MergeRunOnOrigin`,
  `CloseRun`.
- **Invariants asserted after every step:**
  1. **PR purity:** `M` is never an ancestor of any `Root` run; each
     run's commit graph and tree are byte-for-byte identical to running
     without `M` (except when explicitly targeted by `MoveToRun`).
  2. **Committed-only visibility:** `RunUncommittedEdit` never alters
     `M` or the megamerge working tree until committed.
  3. **Read-only `main`:** `main` only ever moves on `FetchAdvanceMain`.
  4. **Zero lost user edits:** non-conflicting edits in `@` survive any
     sequence of `RunCommit`, `ForkAndLand`, `ExcludeRun`, `IncludeRun`,
     `FetchAdvanceMain`, `UpdateAllFromMain`, `MergeRunOnOrigin`, and
     `CloseRun`.
  5. **Resolution survival & pruning:** a conflict resolution recorded
     in `M` survives unrelated commits on either conflicting parent
     (proving in-place rebase rather than recreate), and 3-way conflict
     + exclude/re-include churn never corrupts `M` or leaks into arms.
  6. **Idempotency:** consecutive `refresh_megamerge` calls are strict
     no-ops (same commit IDs for `M` and `@`, zero disk churn).
  7. **Non-blocking conflicts:** a conflicted `M` never causes
     `vcs_commit`, `vcs_diff`, or PR replay/shipping on any `Root` run
     to fail.
  8. **Multi-repo atomicity & consistency:** in a 2-repo project, `M` in
     repo A and repo B agree on the included run set, untouched repos
     keep a minimal parent list (`[main]`), and a multi-repo `MoveToRun`
     where one repo conflicts rolls back cleanly so neither repo is
     half-applied.

### Layer 2: Concurrency, coalescing, and routing-queue model

A deterministic concurrency and filesystem stress suite:

- Rapid bursts of `RunCommit`, `Exclude`/`Include`, and `Fetch` across
  parallel runs coalesce cleanly without stale working-copy errors or
  dropped updates.
- `MoveToRun` issued while the target `Root` run is mid-turn queues
  cleanly, leaves the active run's working copy untouched during its
  turn, applies atomically on `TurnEnd`, notifies the run, and refreshes
  `M`.
- **Mid-turn collision recovery:** if the target run edits the same
  lines before `TurnEnd`, applying the queued edit aborts cleanly,
  returns the edit intact to `@`, and notifies the person — never
  injecting conflicts into the agent's branch.
- **Target close/cancel recovery:** closing or cancelling a run with a
  queued edit preserves the edit intact in `@`.
- **Concurrent external editor stress:** a background writer mutating
  files in `<data>/projects/<project-id>/workspace/` while refreshes
  fire verifies snapshot-before-update loses zero bytes.

### Layer 3: UI Reducer `hegel` state-machine model (ADR 0045)

A property-based `hegel` model directly over the Workspace screen's pure
JSON state and reducer:

- Fuzzes arbitrary sequences of user intents (`ToggleExclude`,
  `SelectFile`, `PickTargetRun`, `ClickMoveToRun`, `ClickStartNewRun`,
  `CancelQueuedRoute`, `ClickUpdateFromMain`, `ClickDiscard`)
  interleaved with out-of-order backend events (`WorkspaceUpdated`,
  `ConflictDetected`, `RunClosed`, `QueuedRouteApplied`,
  `QueuedRouteReturned`).
- Asserts after every transition:
  1. **No impossible states:** `Move to run` / `Start new run` /
     `Discard` are never enabled when `@` is clean; `PickTargetRun`
     never points at a closed or excluded run; no orphaned `queued`
     slips remain after a run closes or a route returns.
  2. **Optimistic convergence:** every optimistic include/exclude toggle
     converges to backend truth once the corresponding snapshot arrives.
  3. **Wire determinism:** full JSON serialize → deserialize round-trip
     yields identical state and pure `view` output (desktop ↔
     `heiko-remote` phone).

### Layer 4: Golden "feel" end-to-end scenarios & visual verification

Five deterministic plain `#[test]` integration scenarios pinning the
core human workflows from `ofcr.se/jujutsu-merge-workflow`:

1. **Parallel integration:** two `Root` runs commit to different files →
   Workspace immediately reflects both and builds cleanly.
2. **Drive-by fix (`Move to run`):** user edits files in Workspace →
   moves them to `run-A` → `run-A`'s workspace and PR diff gain the fix,
   `@` returns to clean, `run-B` is untouched.
3. **Extract to new PR (`Start new run`):** user edits in Workspace →
   starts a new run → new run branches cleanly off `main` with zero
   sibling commits, and joins `M`.
4. **Sibling conflict lifecycle:** `run-A` and `run-B` edit the same
   line → Workspace reports conflict while both runs remain green →
   user resolves in `M` → `run-A` commits to another file and `M` stays
   resolved → `run-A` merges on origin → `M` drops `run-A` cleanly.
5. **One-click update from `main`:** `origin/main` advances → `Update
   from main` slides all included arms, `M`, and local `@` edits cleanly
   onto the new `main`.

UI verification (Slice 4) captures and inspects real screenshots of the
Workspace view via headless sway (`scripts/readme-screenshots.sh`) in
clean, dirty-`@`, queued-route, and conflicted-`M` states (desktop
`1440×900` and `--phone`), audited against `ui-deslop`.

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
  avoids mid-turn noise, queued routing collisions never poison an
  agent's branch, and `M` conflicts never stall individual runs.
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
   Persist per-project megamerge change IDs and per-run `excluded`
   flags; wire serialized, coalesced refreshes onto `vcs_commit`, fork
   landing, run merge/close, `main` fetch, and exclude/include events;
   land Layer 2 concurrency, mid-turn collision, and external-writer
   stress tests.
3. **Slice 3 — Whole-workspace routing, update-from-main & Layer 4 golden scenarios:**
   Implement `update_all_from_main`, queued whole-workspace
   `move_to_run` (with atomic multi-repo checks and collision return to
   `@`), `start_new_run_from_edits`, and scoped `resolve_in_megamerge`;
   land all five Layer 4 golden integration scenarios.
4. **Slice 4 — Dedicated Workspace UI, Layer 3 UI `hegel` model & screenshots:**
   Build the Flat Printed **Workspace** sidebar view (live run rail,
   priority-ordered contextual surface, motivated sidebar badge, pure
   JSON reducer for desktop + `heiko-remote`), default project terminal
   / "Open in editor" to the megamerge workspace, land the Layer 3 UI
   reducer `hegel` model, and verify visually via headless sway
   screenshots.
