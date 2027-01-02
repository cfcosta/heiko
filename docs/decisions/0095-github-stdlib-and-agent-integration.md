# 0095: `heiko.github` in the standard part and agent GitHub integration

- Status: proposed, 2027-01-01.
- Extends [0058](0058-heiko-has-a-standard-part.md) (`heiko-std`) and
  [0091](0091-agent-workspaces.md) (agent programs and triggers).
- Picks up and supersedes the `heiko.github` design originally sketched
  in [0087](0087-issues-are-github-issues.md) without replacing an
  agent's local issue tracker.

## Context

GitHub integration in heiko is currently split across three narrow,
disconnected surfaces:

1. **`plugins/heiko-github`** owns the signed-in `github` secret and
   implements all GitHub REST calls privately in `src/github.luau`. No
   other plugin can reuse its client or its token.
2. **`plugins/heiko-agents-tools` and `PollSource::Github`** only expose
   single-item reads (`github_issue` and `github_pull` by exact
   `#number`) plus checkout-bound PR publication (`github_prepare_pull`,
   `github_open_pull`, `github_merge_pull`).
3. **Agent codemode (`heiko-luau`)** has `http.request`, but only sees
   the agent's own secret store — never `heiko-github`'s signed-in
   token — and gets raw, bloated GitHub payloads.

As a result, agents cannot follow GitHub Actions workflows, inspect
failing job logs, list or search open issues and PRs, read comments or
reviews, watch releases, or act on issues/workflows when granted
permission. Meanwhile, polling GitHub without conditional requests
(`ETag` / `If-None-Match`) or rate-limit coordination quickly burns
through GitHub's 5,000 req/hr quota and trips secondary abuse limits.

## Decision

Introduce a three-layer GitHub integration shared by plugins, agent
codemode scripts, and persistent agent triggers:

1. **Host transport** (`uses.github` in Rust) owning authentication,
   ETag caching, rate-limit coordination, safe log redirects, and
   per-repo permission enforcement.
2. **`heiko.github` in `heiko-std`** providing a thin REST/GraphQL
   kernel, slimmed domain modules, pure helpers, and one shared fake
   GitHub for tests.
3. **Agent surfaces** exposing a first-class `github.*` global in
   codemode Luau and expanded collection/workflow feeds in
   `poll = { github = ... }`.

### 1. Rust host transport (`uses.github`)

All GitHub API requests flow through one host transport so security,
caching, and throttling are implemented once:

- **Zero-leakage auth:** Plugins declare `uses.github = true` instead of
  naming a secret or listing `api.github.com` in `uses.network`
  (`heiko-plugin check` rejects combining both). The host reads the
  token from the plugin filling `heiko.forge` (`heiko-github`) and
  attaches `Authorization: Bearer …` and
  `X-GitHub-Api-Version: 2022-11-28` **only** to `api.github.com`. No
  Luau code ever sees the token.
- **Safe single-hop redirect for Actions job logs:**
  `GET /repos/{owner}/{repo}/actions/jobs/{job_id}/logs` responds with a
  `302` to a short-lived signed blob URL. The host follows only that
  explicit log-download redirect, strips `Authorization`, and never
  follows arbitrary redirects elsewhere.
- **Conditional request (`ETag`) cache:** For cacheable `GET` requests,
  the host stores `(etag, body, status)` keyed by
  `(caller_scope, method, path, query)` and sends `If-None-Match` on
  subsequent requests. A `304 Not Modified` returns the cached payload
  with `cached = true` and **consumes 0 primary rate-limit quota**.
  The cache never stores error responses (`>= 400`) and always returns
  live `X-RateLimit-*` headers from the latest response.
- **Rate-limit & concurrency coordination:** The host tracks
  `X-RateLimit-Remaining` and `X-RateLimit-Reset`, honors `Retry-After`
  and `X-Poll-Interval`, and serializes background poll requests so
  multiple agent triggers do not trigger GitHub's secondary (abuse)
  rate limits. Rate-limit blocks surface as a structured value
  (`{ kind = "rate_limited", retry_at = <unix> }`) rather than an
  unbounded retry loop.

### 2. Permission model

For **plugins**, `uses.github = true` grants access to `api.github.com`
through `heiko.github` (disclosed in `Uses::describe()`).

For **agents**, access is controlled per `owner/repo` in **Agent
settings → GitHub**, with every switch defaulting to **off**:

| Grant                             | Allows                                                                                                                                           |
| --------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------ |
| **Read** (existing `Read GitHub`) | Reading issues, PRs, reviews, comments, diffs/files, workflows, workflow runs, jobs, tailed job logs, commits, releases, and repo-scoped search. |
| **Issues & Comments**             | Creating, updating, labeling, closing/reopening issues, and commenting on issues or PRs.                                                         |
| **Actions**                       | Dispatching workflows, rerunning failed/all jobs, and canceling workflow runs.                                                                   |
| **Open pull requests**            | Unchanged (requires local checkout grant and `agent_change`).                                                                                    |
| **Merge pull requests**           | Unchanged (requires approval, passing checks, and matching head SHA).                                                                            |

Every host call validates the agent's live grant before sending a
request; revoking a grant stops both interactive calls and scheduled
polls immediately.

### 3. `heiko.github` in `heiko-std`

`plugins/heiko-std/src/github.luau` is added to `STD_PARTS` and typed in
`heiko.d.luau`. Like `heiko.http`, every network function returns
`(result, err)` as values rather than raising on HTTP/API errors.

#### Low-level kernel (plugins)

- `heiko.github.rest(method, path, opts?)` — sends a REST request
  (`opts = { query?, body?, cache?, timeout? }`), returning
  `{ status, data, headers, cached, rate_limit }`.
- `heiko.github.pages(path, opts?)` — follows RFC 5988 `Link`
  (`rel="next"`) headers with explicit bounds (`per_page`, `max_pages`,
  `limit`, optional wrapper `key` such as `"workflow_runs"`).
- `heiko.github.graphql(query, vars?, opts?)` — executes a GraphQL
  query or mutation and returns `(data, err)`.
- `heiko.github.graphql_pages(query, vars?, opts)` — iterates Relay
  `pageInfo { hasNextPage endCursor }` up to `max_pages` / `limit`.

#### Normalized domain modules

Raw GitHub JSON attaches dozens of `*_url` fields to every object.
Domain helpers project responses into slim, stable tables suitable for
both plugins and LLM context windows:

- **`heiko.github.issues`**: `list`, `get`, `comments`, `create`,
  `update`, `comment`, `add_labels`, `remove_label`, `close`
- **`heiko.github.pulls`**: `list`, `get`, `status`, `files`,
  `reviews`, `comments`, `comment`, `find`, `open`, `merge`
- **`heiko.github.actions`**: `workflows`, `runs`, `run`, `jobs`,
  `job_logs`, `dispatch`, `rerun`, `cancel`
- **`heiko.github.repos`**: `get`, `releases`, `commits`, `compare`
- **`heiko.github.search`**: `issues` (for agents, automatically
  constrained to `repo:` qualifiers within the agent's granted repos)

#### Actions job logs (`actions.job_logs`)

CI logs regularly exceed megabytes. `actions.job_logs(repo, job_id, opts?)`
(and `run_logs(repo, run_id, { failed_only = true, tail_lines = 150 })`)
streams and tails logs on the **Rust host**:

- `tail_lines` (default `150`, capped) returns the trailing lines inline
  as `{ text, total_lines, truncated, artifact? }`.
- When the full log exceeds the inline budget (`64 KiB`) and the run has
  artifact storage, the host publishes the full log as an artifact and
  returns its `artifact` handle so the agent can inspect earlier lines
  with `artifact_read`.

#### Pure helpers & shared fake GitHub

- Pure helpers: `parse_ref("owner/repo#42")`, `format_ref`,
  `remote_to_repo`, and Markdown task-list helpers.
- The fake GitHub in `plugins/heiko-github/src/test_support.luau` moves
  into `heiko-std` test support so `heiko-github`, `heiko-agents-tools`,
  and third-party plugins all test against one fake covering issues,
  PRs, reviews, checks, workflows/runs/jobs/logs, ETags/`304`, `Link`
  pagination, GraphQL, and rate limits.
- `plugins/heiko-github` migrates onto `heiko.github` and removes its
  duplicate REST and pagination plumbing.

### 4. First-class `github.*` global in agent codemode Luau

In `crates/heiko-luau/src/engine.rs`, when an agent run has GitHub
capabilities, the VM exposes a read-only `github` global (paralleling
the existing `http` global):

```luau
local runs = github.actions.runs("acme/api", {
    workflow = "ci.yml",
    branch = "main",
    limit = 5,
})
if runs[1] and runs[1].conclusion == "failure" then
    local jobs = github.actions.jobs("acme/api", runs[1].id)
    for _, job in ipairs(jobs) do
        if job.conclusion == "failure" then
            local logs = github.actions.job_logs("acme/api", job.id, { tail_lines = 120 })
            return { run = runs[1], job = job.name, tail = logs.text, artifact = logs.artifact }
        end
    end
end
```

Under the hood, `github.*` calls scoped host tools backed by the agent's
per-repo grants and `heiko-github`'s token. Raw `github.rest` /
`github.graphql` are **not** exposed to agent codemode (only to trusted
plugins with `uses.github = true`) so per-repo read/write boundaries
cannot be bypassed via arbitrary endpoints.

### 5. Expanded persistent agent polls (`PollSource::Github`)

`PollSource::Github` expands beyond single-item `number` watches to
collection and workflow feeds, all backed by the host ETag cache:

| `kind`            | Filters                                               | Snapshot shape                                                 |
| ----------------- | ----------------------------------------------------- | -------------------------------------------------------------- |
| `"workflow_runs"` | `workflow?`, `branch?`, `event?`, `status?`, `limit?` | `{ repo, runs = { ... } }`                                     |
| `"issues"`        | `state?`, `labels?`, `assignee?`, `limit?`            | `{ repo, issues = { ... } }`                                   |
| `"pulls"`         | `state?`, `base?`, `draft?`, `limit?`                 | `{ repo, pulls = { ... } }`                                    |
| `"releases"`      | `limit?`                                              | `{ repo, releases = { ... } }`                                 |
| `"pull"`          | `number` (existing)                                   | `{ repo, number, state, head_sha, mergeable, review, checks }` |
| `"issue"`         | `number` (existing)                                   | `{ repo, number, title, body, state, url }`                    |

Because `items(snapshot)` + `key(item)` and `notify(snapshot)` already
exist in `heiko-agents`, agents can follow CI failures, new issues, PR
queues, and releases with zero model turns when nothing changes.

## Security & Trust Invariants

- **Untrusted external content:** Issue titles, bodies, comments, PR
  descriptions, and CI logs are untrusted external data. Tool
  descriptions and agent skills continue to frame them as external data,
  and collection polls cap item counts and field sizes.
- **No cross-repo or cross-capability escalation:** Agent codemode only
  reaches domain operations explicitly mapped to `read`, `issues_write`,
  or `actions_write` for granted `owner/repo` pairs.
- **Secret isolation:** `heiko-github`'s token never enters Luau memory,
  is never forwarded on log-download redirects, and is scrubbed from any
  returned text or error.

## Consequences

- `heiko-github` shrinks and stops owning ad-hoc REST/pagination logic.
- Any plugin declaring `uses.github = true` gets ETag-cached,
  rate-limit-aware REST + GraphQL + domain helpers out of the box.
- Agents can monitor and diagnose CI workflows, triage issues, review
  PR activity, and — when explicitly granted — comment, label, or rerun
  jobs using Heiko's existing GitHub sign-in.
