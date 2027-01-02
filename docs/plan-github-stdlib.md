# Plan: Build ADR 0095 (`heiko.github` stdlib & agent GitHub integration)

Order of work for [ADR 0095](decisions/0095-github-stdlib-and-agent-integration.md).

Each phase is built in its own `jj` workspace, verified with
`cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets`,
`cargo nextest run --release` on affected crates, and
`heiko-plugin test` on affected Luau packages, then landed on `main` as
a clean conventional commit.

No phase leaves compatibility shims or dead helpers behind: once
`heiko-github` moves onto `heiko.github`, delete its private REST and
pagination helpers.

---

## Phase 1: Host GitHub transport (`uses.github`)

**Goal:** One Rust transport that injects `heiko-github`'s token to
`api.github.com`, caches ETags (`304`), coordinates rate limits, and
handles single-hop signed log redirects safely.

- **`crates/plugins/heiko-luau-plugins`:**
  - Add `github: bool` to `Uses` and disclose it in `Uses::describe()`.
  - Reject `uses.github = true` combined with `api.github.com` in
    `uses.network` in manifest validation (`heiko-plugin check`).
  - Add `cmd.github.request` (and `cmd.github.download_log`) command
    ops gated by `uses.github`.
- **`crates/heiko-net` (or dedicated `github` module in `heiko-net`):**
  - Implement `GithubTransport`:
    - Token lookup from the `heiko.forge` plugin's secret store (never
      exposed to Luau, scrubbed from all outputs/errors).
    - Host-pinned to `api.github.com` (configurable base URL for tests).
    - Bounded in-memory ETag cache (`(scope, method, path, query) ->
      (etag, status, body, headers)`) sending `If-None-Match`; on `304`,
      return cached body with `cached = true` and **fresh** rate-limit
      headers. Never cache `>= 400`.
    - Rate-limit state tracking `X-RateLimit-Remaining`,
      `X-RateLimit-Reset`, `Retry-After`, `X-Poll-Interval`; per-host
      serialization semaphore for background polls; structured
      `rate_limited` error with `retry_at`.
    - Single-hop redirect handler for job logs that strips
      `Authorization`, tails to `tail_lines`, and optionally spills full
      logs (>64 KiB) to `heiko-artifacts`.
- **Tests:**
  - `hegel` property/model test for the ETag cache & rate-limit state
    machine (stale header isolation, `304` hits, error non-caching,
    backoff windows) + pinned unit tests for each edge case.
  - Integration test in `crates/heiko-built-in-tests` verifying token
    injection only hits `api.github.com`, never leaks to plugins without
    `uses.github`, and is stripped on log redirects.

---

## Phase 2: `heiko.github` kernel + shared fake in `heiko-std`, migrate `heiko-github`

**Goal:** Ship `plugins/heiko-std/src/github.luau` with the REST/GraphQL
kernel, pure helpers, and shared fake GitHub; migrate `heiko-github`
onto it.

- **`plugins/heiko-std/src/github.luau` + `STD_PARTS` + `heiko.d.luau`:**
  - Kernel: `rest(method, path, opts?)`, `pages(path, opts?)` (RFC 5988
    `Link` header with `max_pages`/`limit`/`key`), `graphql(query, vars?,
    opts?)`, `graphql_pages(query, vars?, opts)`.
  - Pure helpers: `parse_ref`, `format_ref`, `remote_to_repo`,
    `encode_query`, Markdown task-list helpers.
- **Shared fake GitHub (`plugins/heiko-std/src/tests.luau` or `github_fake.luau`):**
  - Promote and extend `plugins/heiko-github/src/test_support.luau` to
    simulate repos, issues, comments, PRs, reviews, checks, workflows,
    runs, jobs, redirected job logs, ETags/`304`, `Link` pagination,
    GraphQL, and primary/secondary rate limits.
- **`plugins/heiko-github`:**
  - Declare `uses.github = true` (keep `github.com` in `uses.network`
    only for device OAuth flow).
  - Replace `api`, `all_pages`, and query encoding in `src/github.luau`
    with `heiko.github`.
- **Tests:**
  - `heiko-plugin test plugins/heiko-std` (cases + properties for pure
    helpers, `Link` pagination, `304` caching, rate-limit handling).
  - `heiko-plugin test plugins/heiko-github` and
    `cargo nextest run --release -p heiko-built-in-tests -E 'test(/^github::/)'`.

---

## Phase 3: `heiko.github` domain modules (slim projections)

**Goal:** Add normalized, LLM-friendly domain modules to `heiko.github`.

- Add to `plugins/heiko-std/src/github.luau` (or split into internal
  modules loaded by `github.luau`):
  - `heiko.github.issues`: `list`, `get`, `comments`, `create`,
    `update`, `comment`, `add_labels`, `remove_label`, `close`.
  - `heiko.github.pulls`: `list`, `get`, `status`, `files`, `reviews`,
    `comments`, `comment`, `find`, `open`, `merge`.
  - `heiko.github.actions`: `workflows`, `runs`, `run`, `jobs`,
    `job_logs`, `run_logs` (`failed_only`, `tail_lines`), `dispatch`,
    `rerun`, `cancel`.
  - `heiko.github.repos`: `get`, `releases`, `commits`, `compare`.
  - `heiko.github.search`: `issues`.
- Every projection strips GitHub's redundant `*_url` bloat and bounds
  list lengths (`limit` default 30, max 100).
- **Tests:** Unit + property tests in `plugins/heiko-std/tests/github.luau`
  verifying projection shapes, bounds, error values, and log tailing.

---

## Phase 4: Agent GitHub permission model & Settings UI

**Goal:** Extend per-repo agent grants from a single `Read GitHub` flag
to explicit `read`, `issues_write`, and `actions_write` grants (keeping
`publish` and `merge` unchanged).

- **`crates/heiko-ui-plugin/src/agents/github.rs` & `crates/plugins/heiko-agents`:**
  - Extend per-repo GitHub grant struct to `{ read, issues_write,
    actions_write }` (all default `false`), preserving existing
    `publish` and `merge` checkout grants.
  - Update `agent_repositories({}).github` to report granted
    capabilities per repo (`{ repo, read, issues_write, actions_write }`).
  - Enforce grant checks in the host before every read or write call.
- **Settings UI (`crates/heiko-ui-rune` / `crates/heiko-ui`):**
  - Update **Agent settings → GitHub** to show the toggles per granted
    remote.
  - Verify visually via headless sway screenshots
    (`scripts/readme-screenshots.sh`).
- **Tests:** Grant enforcement tests (revocation immediately blocks
  reads, writes, and polls; write without `issues_write` or
  `actions_write` fails cleanly).

---

## Phase 5: First-class `github.*` global in agent codemode (`heiko-luau`)

**Goal:** Give agent codemode scripts an ergonomic `github.*` API backed
by the agent's grants and `heiko-github`'s token, with artifact spill
for large CI logs.

- **`crates/plugins/heiko-agents-tools` & host bridge:**
  - Register scoped nested GitHub tools (read, issues_write,
    actions_write) that route through `heiko.github` / `GithubTransport`
    and attach artifact storage for `job_logs`.
- **`crates/heiko-luau/src/engine.rs`:**
  - Inject a read-only `github` global (paralleling `http_bytecode()`)
    when the run has GitHub tools, exposing `github.issues.*`,
    `github.pulls.*`, `github.actions.*`, `github.repos.*`, and
    `github.search.*`.
  - Do **not** expose raw `github.rest` or `github.graphql` to agent
    codemode.
- **Tests:** Codemode Luau tests in `crates/heiko-luau` and
  `crates/heiko-built-in-tests` verifying `github.actions.runs`,
  `github.actions.job_logs` (inline tail + artifact spill), permission
  denials, and zero token exposure.

---

## Phase 6: Expanded `PollSource::Github` feeds, examples & docs

**Goal:** Let agents continuously follow CI workflows, issue queues, PRs,
and releases in persistent programs without model turns when idle.

- **`crates/heiko-ui-plugin` & `crates/plugins/heiko-agents`:**
  - Extend `github::Read` and `PollSource::Github` to support
    `workflow_runs`, `issues`, `pulls`, and `releases` alongside
    existing `pull` and `issue` by `number`.
  - Update `heiko.luau` trigger validation and watcher display strings.
  - Ensure all poll reads share the host ETag cache and serialized poll
    queue.
- **Examples & skills (`plugins/heiko-skills/skills/heiko-agents/`):**
  - Add `examples/ci-watch/` (watch failing workflow runs on a branch)
    and `examples/issue-watch/` (watch newly labeled issues).
  - Update `SKILL.md`, `plugins/heiko-agents-tools/src/program.luau`,
    and `docs/reference/vcs.md`.
- **Tests:** Poll trigger validation, ETag `304` deduplication across
  repeated ticks, and `heiko-plugin test plugins/heiko-agents-tools` +
  `tests/shipped.rs` (confirming built-in skills remain
  language-neutral).
