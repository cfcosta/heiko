# 0078: Always-on project megamerge workspace

- Status: accepted. Expands
  [0076](0076-projects-own-runs-and-workspaces.md) (project-owned
  workspaces) and
  [0077](0077-pr-centric-multi-repo-landing-and-issues.md) (PR-centric
  multi-repo landing); follows
  [0024](0024-landings-queue-while-the-parent-works.md) for queuing
  writes into an active run,
  [0043](0043-local-repositories-in-place.md) for non-bookmark Git
  refs under `refs/heiko/`,
  [0045](0045-everything-is-a-plugin.md) for pure serializable UI state, and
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
          [ Project Megamerge Workspace (heiko-megamerge-<project-id>) ]
          @  (user's working copy above M; empty unless edited; M..=@ preserved)
          │
          M  (always-on multi-parent merge commit — Head::Megamerge(ProjectId))
       ╱  │  ╲
  run-A run-B run-C   (committed heads of isolated Root runs → PRs)
       ╲  │  ╱
         main         (read-only mirror of origin/<default-branch>)
```

- **Crash-atomic identity via `Head::Megamerge(ProjectId)` (no
  `projects.json` dual-store state):** `M` is tracked inside the jj/Git
  repository itself via workspace `heiko-megamerge-<project-id>`, claim
  file `.jj/heiko-megamerge`, and internal Git ref
  `refs/heiko/megamerge/<project-id>` written by `heads::settle` inside
  `colocate::commit` (following ADR 0043). Storing `M` inside the repo
  rather than `projects.json` eliminates crash-desync windows between jj
  transactions and JSON config writes, keeps `M` invisible to
  `git branch`, `git push --all`, and `Head::run_of` sweep, and
  preserves the entire user stack `M..=@` even if a power user runs
  `jj commit` manually inside the workspace. Local `main` remains
  read-only per ADR 0077.
- **Colocated Git worktree & `direnv` integration:** each
  `<workspace>/<repo-name>/` is linked as a colocated Git worktree whose
  Git `HEAD` and index track `M` (`colocate::keep_in_step`), so external
  editors (VS Code, Zed, Neovim `gitsigns`) and `git status` show _only_
  "Your changes" (`M..=@`). Project workspace roots are whitelisted in
  `heiko-direnv` alongside run workspaces so `.envrc` environments load
  transparently.
- **1-repo vs multi-repo interactive directory target:**
  - For **1-repository projects**, `Open terminal` (spawning the
    person's `$TERMINAL` / platform terminal) and `Open in editor`
    resolve directly to `<data>/projects/<project-id>/workspace/<repo>/`
    so `cargo`, `npm`, `jj`, `git`, `.envrc`, and LSPs work at root.
  - For **2+ repository projects**, `Open terminal` opens `<workspace>/`
    (with a per-repository picker) and `Open in editor` writes/opens
    `<workspace>/<project>.code-workspace` across all mounted repos.

### 2. Membership lifecycle (which runs are parents of `M`)

- **Included by default:** every top-level (`Root`) run that is active
  or `In review` (combining SQLite `kind == Root && ending.is_none() &&
  !megamerge_excluded` with `ProjectList.closed` so UI-closed/CRDT-closed
  runs are excluded consistently) is automatically a parent of `M`.
- **Committed heads only (`run@-`):** `M` merges only each included
  `Root` run's **committed** head (`Head::Run`), never its uncommitted
  working-copy WIP (`run@`). Per ADR 0014, agents commit at reviewer
  boundaries via `vcs_commit` (and `commit_pending` at run finish), so
  merging committed heads keeps `M` clean, buildable, and free of
  half-written mid-turn edits.
- **Excluded automatically:**
  - `Fork` and `Subagent` runs are **not** direct parents of `M`. Forks
    fold into their parent `Root` run (ADR 0076/0077); once landed, `M`
    picks up their commits through the parent.
  - Finished, dropped, or closed runs are removed from `M`'s parents
    automatically.
- **Per-run include / exclude toggle:** the person can exclude (mute)
  any `Root` run from `M` (persisted as `runs.megamerge_excluded` in
  SQLite) and re-include it later. Excluding affects only `M`'s parent
  list; the run's own workspace, conversation, and pull requests
  continue untouched.
- **Minimal parent set per repository:** if an included `Root` run has
  no commits ahead of `main` in repository `R`, `R`'s `M` omits that
  redundant parent. When 0 included runs have commits in `R`, `M`'s sole
  parent is `main`.

### 3. Keeping `M` live without breaking parallel runs

- **Agent runs stay isolated:** each `Root` run continues to execute in
  its own `<runs>/<ws-name>/<repo-name>/` workspace. Agents never write
  into the megamerge workspace during normal turns, preventing file-edit
  races and build-output collisions between concurrent runs.
- **In-place rebase of `M` with per-path resolution pruning:** when the
  parent set changes from `P_old` to `P_new`, heiko computes
  `old_base = merge_trees(P_old)` and `new_base = merge_trees(P_new)`
  and updates `M` in place (preserving `M`'s change ID and rebasing the
  descendant user range `M..=@`) using **per-path pruning**:
  1. **Clean in `new_base` after textual conflict:** for any path `p`
     where `old_base[p]` was conflicted and `new_base[p]` is
     conflict-free (e.g. a conflicting parent was excluded or merged),
     `M'[p]` snaps back to `new_base[p]` — preventing 3-run phantom
     conflicts or leaked lines from an excluded parent when an unrelated
     file still conflicts elsewhere in `M`.
  2. **Still conflicted in `new_base`:** `M[p]`'s prior resolution is
     rebased onto `new_base[p]`; if that rebase yields a resolved value,
     the user's resolution survives; if it yields a conflict (a parent
     modified the same conflicted hunk or a side changed incompatibly),
     `M'[p]` snaps to `new_base[p]` (a clean fresh conflict between the
     current parents, never a nested conflict-of-conflict).
  3. **Semantic (non-textual) integration edits in `M`:** edits recorded
     directly in `M` on paths that were clean in `old_base` record the
     participating parent set and are retained only while all
     participating parents remain in `P_new`.
- **Detach before `abandon_beyond` & startup sweep protection:**
  `Host::sweep` protects `heiko-megamerge-*` workspaces, and dropping or
  closing a run detaches it from `M`'s parents _before_ calling
  `abandon_beyond` so `jj-lib`'s `rebase_descendants()` never rewrites
  `M` with duplicate `main` parents or leaves disk stale.
- **Automatic refresh & live external-edit triggers:**
  - `M` refreshes via a direct `on_commit` observer on `RunWorkspace`
    (covering both mid-turn `vcs_commit` and post-`RunEnd`
    `commit_pending`), fork landing, run create/exclude/include/merge/
    close/CRDT-close, and `origin/<default-branch>` fetch.
  - External edits saved in the person's editor or terminal are detected
    live via coalesced `snapshot_megamerge` triggers on window focus,
    entering `Route::Workspace`, and a debounced (300 ms) active-project
    filesystem watcher that ignores `.jj/`, `.git/`, `target/`,
    `node_modules/`, and `.direnv/`.
- **Incremental `mtime`-preserving disk updates:** `refresh_megamerge`
  snapshots `@` first (3-way merging `WorkingCopyStale` disk edits) and
  checks out updates exclusively via `LockedWorkspace::check_out` (never
  re-running full `reflink::check_out`), preserving `mtime` and inodes
  on all untouched files so `cargo`, `vite`, and `tsc --watch` caches
  stay warm.
- **Serialized, coalesced refreshes:** megamerge updates are serialized
  per project (`ProjectState` → sorted `RepoState` lock order). When the
  effective parent list and disk working copy are unchanged, refresh is
  a strict no-op (identical commit IDs, zero disk churn).

### 4. First-class megamerge operations

The core operations from the Jujutsu megamerge workflow become explicit
project-level actions in `heiko-vcs-host` and the UI:

1. **Update from `main` (safe idle-arm rebase):** fetches
   `origin/<default-branch>` across project repositories, skips (or
   queues until `RunEnd`) any arm currently executing a turn, and
   preflights each idle included arm onto the new `main`. All clean arms
   rebase atomically (updating `Head::Run`, `MovedOnto`, and any `Fork`
   descendants), while any arm that conflicts with the new `main` stays
   on its prior base so its conflict against `main` surfaces non-blockingly
   in `M` with a one-click **Rebase & resolve in `<run>`** action.
2. **Move to run (whole-workspace mint-commit routing):** folds **all**
   of "Your changes" (`M..=@`) across touched repositories and **mints a
   new commit** on top of a chosen included `Root` run's committed head
   (`3-way merge(base = M, ours = run_head, theirs = @)`), with an
   optional 1-line title input (or model-generated Conventional Commit
   description per ADR 0014). Minting a commit rather than `squash
   --into` works safely when the target run has 0 commits ahead of
   `main` (never touching immutable `main`) and never corrupts the scope
   of an earlier clean commit. It advances `Head::Run`, rebases and
   checks out the target run's workspace on disk, resets `megamerge@` to
   empty, and refreshes `M`.
   - **All-or-nothing across repos:** every touched repository is
     3-way conflict-checked before writing; if `@` depends on lines from
     a sibling run `run-B` that do not exist in `run-A` (or any repo
     conflicts), no repository is mutated, `@` stays intact, and the UI
     names the colliding file/run.
   - **Queuing while active (ADR 0024):** if the target `Root` run is
     mid-turn, the routed patch is **queued** (cancellable until
     `RunEnd` + `settle()`). Once the turn settles, heiko checks cleanly
     and applies the commit, refreshes `M`, and informs the run on its
     next turn.
   - **Collision on queued apply:** if the target run edited the same
     lines during its turn so applying the queued patch would conflict,
     heiko aborts cleanly, keeps/returns the edits intact in "Your
     changes" (`@`), and notifies the person — never injecting conflicts
     into the agent's branch. Closing or cancelling the target run
     likewise keeps the edits in `@`.
3. **Start new run (extract `M..=@` with sibling-dependency preflight):**
   preflights the 3-way merge of `(M → @)` onto `main` across touched
   repositories:
   - **If clean:** creates a fresh `Root` run workspace off `main` with
     zero sibling commits as ancestors, commits/applies the extracted
     changes, adds the new run to `M`, and resets `megamerge@` to empty.
   - **If dependent on an active sibling run:** identifies which
     included `Root` run(s) own the overlapping hunks and presents an
     inline Flat Printed choice (_"Depends on `<run>`"_ → **Fork from
     `<run>`** · `Move to <run>` · `Cancel`) instead of creating a
     broken conflicted branch.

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
     unrelated commits on either parent via per-path in-place rebase,
     prunes cleanly when a parent leaves `M`, and never leaks into
     `run-A`'s or `run-B`'s pull request.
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
  project domain — _Workspace_, _Your changes_, _In workspace_ /
  _Excluded_, _Move to `<run>`_, _Start new run_, _Update from main_,
  _Resolve with agent_ — never `jj`, `megamerge`, `squash`, `rebase`,
  `@`, `M`, or raw storage paths.
- **Motivated sidebar indicator only:** the **Workspace** sidebar row
  stays quiet when clean and shows a compact indicator only when `M` is
  conflicted (red mark) or `M..=@` has local edits (dirty mark) — no
  perpetual telemetry pills.
- **Two-column Flat Printed layout (`1440×900`, rules not boxes;
  collapses cleanly on `heiko-phone` / `heiko-remote`):**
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
       inline diff of `M..=@`, optional 1-line commit title input, and
       bottom action bar (**Move to `<run>`** with run picker, `Start
       new run`, `Discard`).
    3. **Combined diff from `main` (when clean):** per-file summary list
       across all included runs against `main` with run attribution and
       repo/run filter, expanding individual `FileDiff` bodies on demand.
- **Bounded wire payloads & pure JSON UI state (ADR 0045):** `Synced`
  replicates lightweight file summaries + bounded inline diffs for
  conflicts and dirty `M..=@` (never leaking host filesystem paths in
  `HostUpdate::for_phones()`), keeping CBOR sync to `heiko-phone`
  instant and desktop/phone reducers deterministic.

### 7. Orthogonal to PR-centric shipping (ADR 0077)

- Shipping a `Root` run is unchanged: heiko replays only that run's own
  stack (`main..run-head`) onto `origin/<default-branch>` and pushes
  `heiko/<issue-or-slug>`.
- When all pull requests of a run are merged (`Ending::Merged`), heiko
  fetches `origin/<default-branch>`, detaches the run from `M`'s parent
  list before workspace cleanup, forgets the run's workspace, and
  refreshes `M`.

## Verification and Models

Because the Workspace sits underneath every project's daily editing and
testing loop, both the `jj-lib` engine, host persistence/crash recovery,
and the UI state machine must be exhaustively model-tested across five
verification layers:

### Layer 1: `hegel` VCS state-machine model (real `jj-lib` + colocated Git worktrees)

A property-based `hegel` state-machine test driving random operation
sequences against an algebraic N-way merge reference model and real
`jj-lib` repositories with linked Git worktrees (1- and 2-repo projects):

- **Operations:** `StartRootRun`, `RunCommit`, `RunUncommittedEdit`,
  `ForkAndLand`, `ExcludeRun`, `IncludeRun`, `UserEditInWorkspace`,
  `ExternalJjCommitInWorkspace`, `MoveToRun`, `StartNewRunFromEdits`,
  `ResolveConflictInM`, `FetchAdvanceMain`, `UpdateAllFromMain`,
  `MergeRunOnOrigin`, `DropRun`.
- **Invariants asserted after every step:**
  1. **PR purity:** `M` is never an ancestor of any `Root` run; each
     run's commit graph and tree are byte-for-byte identical to running
     without `M` (except when explicitly targeted by `MoveToRun`, which
     mints a clean commit on `Head::Run` even on 0-commit runs).
  2. **Committed-only visibility:** `RunUncommittedEdit` never alters
     `M` or the megamerge working tree until committed.
  3. **Read-only `main`:** `main` only ever moves on `FetchAdvanceMain`.
  4. **Zero lost user edits (`M..=@`):** non-conflicting edits and
     external `jj commit` stacks in `M..=@` survive any sequence of
     `RunCommit`, `ForkAndLand`, `ExcludeRun`, `IncludeRun`,
     `FetchAdvanceMain`, `UpdateAllFromMain`, `MergeRunOnOrigin`, and
     `DropRun`.
  5. **Per-path resolution survival & zero phantom leaks:** a conflict
     resolution in `M` survives unrelated commits on either conflicting
     parent, and excluding/dropping a parent `A` from a 3-way `[A, B, C]`
     megamerge immediately eliminates every trace of `A` from `M` even
     when `B × C` still conflict on another path (never producing nested
     conflicts-of-conflicts).
  6. **Colocated Git & `mtime` fidelity:** Git `HEAD`/index in the
     worktree track `M` (`git status` matches `M..=@`), and refreshing
     after `run-A` edits `a.rs` preserves `mtime` and inode on untouched
     `b.rs`.
  7. **Idempotency & op-log hygiene:** consecutive refreshes are strict
     no-ops (same commit IDs, zero ops written), and every written op
     passes `OpLog::assert_all_heikos` without `TOOL_ATTRIBUTE`.
  8. **Non-blocking conflicts & multi-repo atomicity:** a conflicted `M`
     never blocks any `Root` run; 2-repo projects agree on included runs
     and roll back `MoveToRun` atomically if either repo conflicts.

### Layer 2: Concurrency, watcher, and routing-queue stress model

A deterministic concurrency and filesystem stress suite:

- Rapid bursts of `RunCommit`, `Exclude`/`Include`, and `Fetch` across
  parallel runs coalesce cleanly without stale working-copy errors or
  dropped updates.
- `MoveToRun` issued while the target `Root` run is mid-turn queues
  cleanly, leaves the active run's working copy untouched during its
  turn, applies atomically on `RunEnd` + `settle()`, notifies the run,
  and refreshes `M`.
- **Mid-turn collision & close recovery:** if the target run edits the
  same lines before `RunEnd` (or closes/cancels), applying the queued
  edit aborts cleanly and keeps the edit intact in `@`.
- **External editor + watcher stress:** background file writes and
  ignored `target/` churn while refreshes fire verify debounced watcher
  wakeup and `WorkingCopyStale` 3-way merge lose zero bytes.

### Layer 3: UI Reducer `hegel` state-machine model (ADR 0045)

A property-based `hegel` model directly over the Workspace screen's pure
JSON state and reducer:

- Fuzzes user intents (`ToggleExclude`, `SelectFile`, `EditCommitTitle`,
  `PickTargetRun`, `ClickMoveToRun`, `ClickStartNewRun`,
  `ChooseDependencyAction`, `CancelQueuedRoute`, `ClickUpdateFromMain`,
  `ClickDiscard`) interleaved with out-of-order backend events.
- Asserts zero impossible states, optimistic toggle convergence,
  `HostUpdate::for_phones()` path-stripping safety, and exact CBOR/JSON
  round-trip determinism across desktop and `heiko-phone`.

### Layer 4: Golden "feel" end-to-end scenarios & visual verification

Five deterministic plain `#[test]` integration scenarios pinning the
core human workflows from `ofcr.se/jujutsu-merge-workflow` (parallel
integration, drive-by `Move to run` on both 0-commit and N-commit runs,
`Start new run` clean + sibling-dependent fork prompt, 3-run conflict
resolution & exclude lifecycle, and safe `Update from main`), paired
with `1440×900` desktop and `390×844` `--phone` native Rune (`--snap`)
screenshots audited against `ui-deslop`.

### Layer 5: `Fuse` crash-recovery model (`crates/heiko-ui/tests/crash_model.rs`)

Extends `every_write_is_a_place_to_close` (`Fuse` killing the host
between every pair of SQLite and jj operations) across megamerge
provisioning, refresh, exclude/include, `MoveToRun`, `drop_child`, and
startup `Host::sweep`, verifying that restart always converges to the
exact `Head::Megamerge` state with zero lost `@` edits and zero swept
megamerge workspaces.

## Consequences

- **One place to run and test everything:** the person can keep a dev
  server, test watcher, or editor pointed at their project Workspace and
  continuously experience all active and in-review runs working together
  with warm incremental build caches.
- **Earlier integration signal:** cross-run API mismatches, schema
  collisions, and textual conflicts surface immediately in `M` while
  both runs are still active, rather than after the first PR merges.
- **Clean PRs without context switching:** drive-by fixes discovered in
  the integrated tree mint clean commits on an existing run or extract
  into a new PR (with automatic sibling-dependency detection) without
  ever polluting sibling branches.
- **Crash-safe and editor-native by construction:** `Head::Megamerge`
  lives atomically inside jj/Git refs, colocated Git gutters show only
  `Your changes`, `heiko-direnv` loads `.envrc` out of the box, external
  checkouts are never touched, and `M` conflicts never stall runs.
- **Trade-offs:**
  - Each project repository carries one additional jj workspace on disk
    (mitigated by ADR 0061 reflink block-sharing).
  - Conflict resolutions stored in `M` are local integration glue: they
    keep the megamerge buildable while both PRs are open, prune per-path
    when a parent leaves `M`, and are naturally superseded when the
    first PR merges and the second PR rebases onto `origin/main`.

## Implementation slices

0. **Slice 0 — Preparatory refactors (zero behavior change):**
   - _Phase A (`heiko-vcs-host`):_ shared `graph.rs` + per-path tree
     pruning helper, `Head::Megamerge(ProjectId)`, path-parameterized
     `create_workspace_at`/`link_worktree_at`/`forget_workspace_at`,
     `session::mutate_host`, slimmed `checkout.rs`, and N-way
     `tests/common/merge.rs`.
   - _Phase B (`heiko-ui/host`, `heiko-direnv`, `heiko-store*`):_
     `HostConfig` project workspace paths (1-repo vs N-repo),
     `heiko-direnv` project whitelist, `Host::sweep` protection +
     detach-before-abandon seam + sorted multi-repo locks, `RunWorkspace`
     `on_commit` hook, unified active-run query, and SQLite
     `runs.megamerge_excluded`.
   - _Phase C (`heiko-ui-*`, `heiko/main.rs`):_ `Route::Workspace` +
     `ShellRoute`/`phone_tab_bar` cleanup, `&Theme` multi-file diff
     viewer + Flat Printed red-rule/dot primitives in
     `heiko-ui-kit-rune`, typed `DesktopAction` (`OpenUrl` /
     `OpenInEditor` / `OpenTerminal`), and `--demo --open` / `--phone`
     wiring in `crates/heiko/src/main.rs`.
1. **Slice 1 — Megamerge engine in `heiko-vcs-host` + Layer 1 `hegel` model.**
2. **Slice 2 — Host `ProjectState` worker, debounced watcher, Layer 2 concurrency & Layer 5 `Fuse` crash model.**
3. **Slice 3 — `Move to run`, `Start new run`, `Update from main`, `Resolve with agent` & Layer 4 golden scenarios.**
4. **Slice 4 — Flat Printed Workspace UI, Layer 3 UI `hegel` model & desktop/phone native Rune screenshots.**
