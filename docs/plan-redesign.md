# Plan: build ADR 0075

This is the order of work for
[ADR 0075](decisions/0075-projects-an-inbox-issues-and-runs.md):
projects, a per-project inbox, issues that own runs, and the new look.
The concept boards are the reference for every size and color. They are
kept in `docs/design/0075/` (step 0) so they outlive the canvas.

Each step ends with a build, the tests it touches, and one jj commit.
No step keeps a shim for the thing it replaces.

## Done

Every step below is built (2026-12-04).

- **Built:** the kit's tokens and pieces; plugin trees in them; the
  shell, with the phone's bottom bar; projects of several
  repositories; issues that own runs, with the board, the list,
  combinable board/list filters on desktop and phone, the Graph and
  Beads views, and the issue page; the per-project inbox with Waiting
  and Done, kept in the synced state, plus background-project waiting
  indicators on the closed switcher; compaction's own expandable Spine
  card; a run's question drawn as an `.ask` card in the feed on desktop
  and phone (`inbox-ask` and `phone-ask`); every other screen in the
  new look on the desktop and the phone. The 23 boards match their
  screens, compared side by side.
- **Moved to [ADR 0076](decisions/0076-projects-own-runs-and-workspaces.md):**
  a project owns its runs and may have no repository; no main run is
  made per repository; every run has all of its project's repositories
  in its workspace, so the ask to work in another repository is gone;
  any run but a sub-agent forks and spawns; landing is all or nothing
  across the repositories a run touched; memory is one store per
  project. The boards follow it where it changed a rule.
- **Still open,** as ADR 0075 lists: the screen for suggestions and
  its inbox item.

## What the survey found

- One crate draws both shells. `heiko-ui-remote` (about 37k lines) holds
  `Workspace`, the routes, every screen, the sidebar and the transcript,
  for the desktop and the phone. It reaches the kit through glob
  re-exports, so a kit signature change shows up there with no `use`
  line to find it by.
- The look is half tokens, half code. `heiko-ui-kit/src/theme.rs` holds
  one theme built from hex literals; `components.rs` hard-codes the
  offsets, 1.5 px borders, block heights and tick sizes. Tests in
  `theme.rs` assert zero radii and exact hex values.
- Plugins draw data. Every plugin screen is a `tree::Node` tree drawn by
  `heiko-ui-tree`. The node names carry the old look (`Kanji`, `Slip`,
  `Stamp`, `Square`, `Ticks`, `Kind::Hot`). Their drawn trees are held
  in `fixtures/*.json`, which the demo also reads.
- "Repository" is the top of everything: `Route::Repo`, the `AtRepo`
  extension points, `repo_nav` / `repo_data` in Luau, one store per
  plugin and repository, `HostRecord.repo`, one `RunWorkspace` per run,
  one main chat per repository. The store has no repository column.
- "Project" is taken. Today it means the jj working copy a repository
  is imported as (`ProjectSlot`, `ProjectStatus`, `Vcs::is_project`).
- Attention is one function (`Attention::of`) plus badges that plugins
  set on sidebar rows; a badge draws as the diamond.
- There is no pixel test. The checks are layout laws (no zero size, no
  overflow), Luau `t.screen` tests, JSON fixtures, and screenshots taken
  by hand with `scripts/readme-screenshots.sh`.

## Steps

### 0. The reference, in the repository

- `docs/design/0075/`: the board markup and its stylesheet, and
  `scripts/design-boards.sh`, which renders each board to a PNG with a
  headless browser.
- `scripts/design-compare.sh <screen>`: shoots `heiko --demo --open
  <screen>` in the headless compositor and puts it beside the board's
  PNG. This is the check for "matches the concept" in every later step.

### 1. The kit: tokens

- Rename the jj meaning of "project" to "checkout" across the host and
  the catalog (`ProjectSlot` → `CheckoutSlot`, `ProjectStatus` →
  `CheckoutStatus`, `Vcs::is_project` → `is_checkout`), so the word is
  free. Wire names that leave the process keep their spelling and get a
  test that pins them.
- `theme.rs`: the new ground, panel, borders, three inks, violet, lime,
  pink, cyan; Instrument Sans and JetBrains Mono in place of Geist and
  RocknRoll One; real radii (panel 10, card 8 and 10, control 6); the
  type scale the boards use. Roles, syntax and terminal colors follow.
- The theme tests state the new look instead of the old one.
- `design::check` also catches raw `rems(` and `gpui::white()`.

### 2. The kit: components

One function per piece on the boards, each with a kit test that draws it
at three widths under the layout laws:

- status icons (working, done, stopped, ask, ready to land, flagged,
  held, goal) and the line icons the feed uses;
- badge (quiet and hot), pill, name tag, key hint, avatar, maker mark;
- buttons (primary, plain, ghost; small, medium), icon button, segmented
  control, tab, underlined word;
- sidebar row, tree, section label, project switcher and its menu;
- list item (inbox, runs), table, property row, note row;
- bars (20-bar meter with marks and labels; calm variant);
- feed row, feed card, file head, match line, diff line, output line,
  card foot; refusal card; ask card; end card (single and per
  repository);
- composer (the run's and the new-run one) with the sentence of words;
- content panel, top bar, breadcrumb, issue card, board column.

The old pieces that no board uses are deleted with their callers in the
step that redraws the caller: offset print, stamp, slip, square, kanji
mark, display titles.

### 3. Plugin trees in the new look

- `heiko-ui-tree` draws every `Node` with the new components.
- The node set changes once, in lockstep with every built-in plugin and
  the Luau library: `Kanji`, `Slip`, `Stamp`, `Square`, `Pips`,
  `Kind::Hot` and `Ink` go; `Badge`, `Pill`, `Status`, `Bars`, `Icon`
  with the status set, `Card`, `Rows`, `Table`, `Board`, `Tabs` stay or
  arrive. `heiko.d.luau` and `docs/reference/plugins.md` follow.
- Re-bless every `fixtures/*.json`; the layout laws in
  `heiko-ui-tree/tests/laws.rs` generate the new nodes.

### 4. The shell

- `ui/chrome.rs`: the brand, the switcher, New run, Search, Inbox, the
  runs tree, the project's rows, the foot. The rail of tiles goes.
- `workspace/layout.rs`: one rounded content panel with a top bar; the
  phone gets the bottom bar (Inbox, Issues, Runs, More).
- `ui/transcript.rs` and `ui/stretch.rs`: the feed row with its icon on
  the line, cards under the row, the refusal, the running row with Stop.
  ADR 0074's rules hold.
- End cards (`ending`, `interrupted`, `landing`, `queue`, `push`) and
  the composer in the new pieces.
- Check: `run`, `home`, `sidebar-states` against the boards.

### 5. Projects

- Host: `projects.json` replaces `repos.json`. A project has an id, a
  name and its repositories. The catalog, `Workspace`, routes, events
  (`WorkspaceEvent`, `HostUpdate`), the CRDT's hidden list and the
  phone's replica speak of projects.
- Extension points: `AtRepo` → `AtProject`, `SIDEBAR_REPO` →
  `SIDEBAR_PROJECT`, and so on; Luau `repo_nav` / `repo_data` →
  `project_nav` / `project_data`; a plugin's store is per project.
- A run belongs to a project and holds a set of repositories:
  `HostRecord.repos`, one `RunWorkspace` per repository, made when the
  run is allowed into it. Tools resolve paths per repository. Landing,
  the land queue and push work per repository of a run.
- The Repositories screen.
- Tests: the hegel models in `heiko-ui/tests/*_model.rs` gain projects
  and multi-repository runs first, then the code changes under them.

### 6. Issues own runs

- `heiko-issues`: the To land column, the maker, a list of runs per
  issue in place of one claim, moves that wait for a confirmation.
- Starting a run makes or picks an issue; a fork joins its parent's
  issue. Core knows an issue only as the run's `issue` id and asks the
  issues plugin for the rest (core names no plugin).
- The issue page: title, description, runs as tabs, the chat of the
  open run, the panel. `Route::Run` opens it on that run's tab.
- Board and list in the new pieces; the issue with no run.

### 7. The inbox

- A new extension point, `INBOX`: a plugin returns items (icon, title,
  line, time, a detail tree, actions). Core adds its own: stopped runs,
  runs ready to land, unpushed changes, a run asking for a repository.
- Waiting and Done per project, kept in the synced state so the phone
  has them. Answering moves an item to Done.
- `Attention` feeds the inbox; sidebar badges become counts; Home and
  its "Since" list go; the app opens on the inbox.
- Producers: ask, goal, issues (ready to pick up, proposed moves),
  constitution (held answers), MCP (approvals), suggestions, github.

### 8. The remaining screens

New run; constitution; memory (notes, import, settings); MCP servers;
suggestions; plugins; history; models and accounts; phones and pairing;
setup; search; compare; pull request; plan; agents. Each in the new
pieces, on desktop and phone, checked against its board where one
exists and against the kit's rules where none does.

### 9. Closing

- The demo: projects, issues and the inbox in `heiko-demo`; the screen
  list; `scripts/readme-screenshots.sh` retaken; README and the
  reference docs (`plugins.md`, `attention.md`, `testing.md`).
- `tests/ui/layout_sweep.luau` over every screen at both sizes.
- Every board compared with its screen, side by side, and the
  differences closed.
- The workspace-wide checks, then the stack lands on main.

## How the work is checked

- Rust: `cargo nextest run --release` for the crates a step touches,
  the whole workspace before a landing; `cargo clippy --workspace`.
- A bug found on the way gets its model extended and a plain test of
  the exact case.
- Luau: `heiko-plugin test plugins/<name>`; fixtures re-blessed only
  when the drawn tree was meant to change, and read before the commit.
- Sight: `scripts/design-compare.sh` for every screen a step changes.
