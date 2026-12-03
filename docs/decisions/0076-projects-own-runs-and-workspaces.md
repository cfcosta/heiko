# 0076: Projects own runs, workspaces, and multi-repo landing

- Status: accepted. Supersedes the repository-owned main chat of
  [0015](0015-a-main-chat-per-repository.md) and refines
  [0075](0075-projects-an-inbox-issues-and-runs.md) (removing the
  cross-repo ask and permanent main runs).
- Date: 2026-12-03

## Context

ADR 0075 made the **project** the unit the person switches between,
holding repositories, issues, runs, an inbox, constitution, memory, and
MCP servers. Underneath, however, the runtime still carried ADR 0015's
repository-centric model:

- Every repository automatically created a permanent `"main"` run
  (`Listed.main`, `Repo.main`, `RunKind::Main`). Every normal chat was
  a fork of that repository's `"main"` run.
- A run started in one `home_repo` and had to ask permission
  (`enter_repository` / `Ask::Enter`) before touching another repository
  of the same project.
- Projects with 0 repositories could not exist: `ProjectList::settle`
  deleted empty projects, `Catalog::listed_projects` hid them, the New
  project screen disabled creation until a repository was picked, and
  `heiko-mcp-host` required a `home: &RepoCtx`.
- Only `"main"` runs could fork or spawn sub-agents, Memory stayed
  keyed per-repository (`@<repo>:` prefixes), and standalone Agents
  were modeled as synthetic Git repositories with a `"main"` chat.

This split ownership created friction everywhere: users could not create
a project without cloning a repo first, every repo cluttered the project
with a pre-created `"main"` chat, and multi-repo runs felt bolted onto a
single-repo abstraction.

## Decision

### 1. Project is the sole root (0, 1, or N repositories)

A **project** owns 0, 1, or N repositories, its issues, its runs, its
inbox, its constitution, its memory, its suggestions, and its MCP
servers.

- Projects with **0 repositories** are first-class: they can be created
  on the New project screen without picking a repository, persisted in
  `projects.json`, listed in the project switcher, and run chats
  normally (without VCS workspaces, landing, or pushing).
- Removing a project's last repository leaves the project intact with 0
  repositories rather than being refused or deleting the project.
- Repositories are managed on the project's **Repositories** screen.
  The sidebar has no repository switcher or per-repository header
  controls.
- There are **no permanent `"main"` runs**. A project starts with 0
  runs; runs are created on demand.

### 2. Uniform project workspaces for every run

Every run belongs to a single `ProjectId` and has a workspace directory
`<run-ws>/`:

- Each repository in the project is mounted as a subdirectory
  `<run-ws>/<repo-name>/` — **even when a project has only 1
  repository** — so paths stay uniform when a second repository is added
  later.
- A top-level run (`RunKind::Root`) branches each mounted repository's
  jj workspace off that repository's `main` bookmark.
- A 0-repository project gets a plain `<run-ws>/` directory with no jj
  workspaces.
- Because all repositories of the project are mounted together from the
  start, the agent can read and edit across them freely. The
  `enter_repository` tool, `Ask::Enter`, `EnteredRecord`, and `home_repo`
  are removed.

### 3. Stacked forking and sub-agents

- **Forking:** Any non-sub-agent run (top-level or forked) can be forked
  at a turn. The fork (`RunKind::Fork { parent, fork_seq }`) copies the
  parent's conversation up to `fork_seq` and branches each mounted
  project repository off the parent's commit at that turn.
- **Sub-agents:** Any non-sub-agent run (top-level or forked) can spawn
  sub-agents (`RunKind::Subagent`). Sub-agents still cannot spawn nested
  sub-agents.

### 4. All-or-nothing multi-repo landing

Landing applies a run's changes across every repository the run actually
modified (untouched repositories are skipped):

- **Top-level run (`parent = None`):** lands onto the `main` bookmark of
  each touched repository.
- **Forked run (`parent = Some(p)`):** lands back into `p`'s workspaces
  across each touched repository (queuing while `p` is running). If `p`
  has already been closed or abandoned, the fork re-parents to top-level
  and lands onto each touched repository's `main` bookmark.
- **All-or-nothing conflict check:** before advancing any target
  (`main` or `parent`), every touched repository is checked for rebase
  conflicts. If any repository conflicts, no target is advanced and the
  conflict is surfaced for resolution.
- **Pushing and pull requests** remain per-repository actions on each
  repository's `main` bookmark or branch.

### 5. Project-scoped plugins and standalone Agents

- **Memory (`plugins/heiko-memory`):** one shared memory store per
  Project (plus User scope), removing per-repository `@<repo>:` prefixes
  and per-repository import banners.
- **MCP (`heiko-mcp-host`):** `Place` is keyed by `ProjectId` with
  `repos: Vec<(String, PathBuf)>` (no mandatory `home: &RepoCtx`), so
  0-repo projects load user and project MCP servers cleanly.
- **Standalone Agents (`heiko-agents-host`):** modeled as Project-owned
  / 0-repo Projects instead of synthetic Git repositories with a `"main"`
  chat.

## Consequences

- **Simpler mental model:** Project → {Repos (0..N), Issues, Runs,
  Inbox, Memory, Constitution, MCP}. No special-case `"main"` run
  lifecycle (`is_main`, `fresh_main`, `Delivery::ToMain`, `MAIN_TITLE`).
- **True multi-repo and non-code workflows:** A single run can edit
  backend + frontend + infra repos in one turn and land them atomically,
  and non-code projects (research, planning, writing) work out of the
  box with 0 repos.
- **Clean break (no migrations):** Per repo policy, `projects.json`,
  `Catalog`, `HostRecord`, and `heiko-store-sqlite` are updated in place
  without compatibility shims.

## Implementation slices

1. **Slice 1 — First-class 0-repo Projects & New Project creation:**
   Allow 0-repo projects in `ProjectList`, `Catalog`, `Host::project_ctxs`,
   `heiko-mcp-host` (`Place`), and the New project screen.
2. **Slice 2 — Project-owned runs & uniform `<run>/<repo>/` workspaces:**
   Mount all project repos as `<run-ws>/<repo-name>/`; remove
   `new_run_repo`, `home_repo`, `EnterRepository`, and `Ask::Enter`.
3. **Slice 3 — Remove permanent `"main"` runs:**
   Delete `Listed.main`, `Repo.main`, `Host::main_of`, `is_main`,
   `fresh_main`, `RunKind::Main`, `Delivery::ToMain`, and
   `ProjectRows.mains`; allow any non-sub-agent run to spawn sub-agents.
4. **Slice 4 — Stacked forking & all-or-nothing multi-repo landing:**
   Allow forking any non-sub-agent run across all mounted project repos;
   implement all-or-nothing conflict-checked landing (top-level → repo
   `main` bookmarks; fork → parent run) with per-target serialization.
5. **Slice 5 — Project-scoped Memory (`plugins/heiko-memory`):**
   Consolidate memory to one store per Project + User scope.
6. **Slice 6 — Standalone Agents as 0-repo Projects (`heiko-agents-host`):**
   Remove the synthetic Git repo + `"main"` chat hack for agents.
7. **Slice 7 — Sidebar/UI polish, demo screens, and visual verification:**
   Clean up remaining repo chrome in sidebar/composer/headers, update
   `heiko-demo`, and verify with headless sway screenshots.
