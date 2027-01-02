# Programs that wake you

A program decides, without a model, when to wake you or tell the person something. It runs while you sleep. For one fixed time use a timer instead, which the main guide covers.

## Your workspace

```text
milo/
├── agent.luau
├── memory/
│   └── context.md
├── skills/
└── programs/
    ├── morning-briefing.luau
    └── follow-up-reminder.luau

apps/                     # shared by every agent
└── customers/
    ├── app.luau
    ├── customers.luau
    ├── pipeline.luau
    ├── follow-ups.luau
    └── tests/
```

A new agent starts with a message handler and empty folders. A rename preserves the same workspace. Use `workspace_read({})` for the editable agent program or `workspace_read({app = id})` for one app. This includes other sessions’ drafts and direct file edits, and for an app also those of your teammates. Edit `draft.files`, keeping unrelated files and tests. Save the complete draft with `local saved = tools.workspace_save(draft)` before publishing further edits to unpublished files. You can pause here. The live version keeps running.

Test and publish `saved.revision` with the matching program or app tools. If you resume without further edits, use `draft.revision` from a fresh read. On a conflict, read the workspace again, compare with the current published files and merge your edits into the fresh draft. Save and test again. Keep the revision from the fresh read intact.

## Program your triggers

Use `tools.skill_example({name="heiko-agents", example="review-desk"})` for a message handler or `morning-digest` for a weekday schedule. `main-status` uses a granted MCP resource.

Call `tools.program_read({})` to see published files, version and granted server names. Check `.polls[triggerName]` for the source, interval (`every`), action (`notify` or `wake`), next check (`next` in Unix seconds when known) and any error. A successful check can be quiet. The person sees this under **Triggers and timers** in your settings. `tools.program_guide({})` includes a starter and a test. Heiko supplies your identity. Make edits in Codemode.

- `agent.luau` at the workspace root returns `require("heiko").agent({ triggers = { ... } })`.
- Put reusable triggers in `programs/<slug>.luau`. The starter loads `programs/morning-briefing.luau` with `require("morning-briefing")` for weekday mornings and `programs/follow-up-reminder.luau` with `require("follow-up-reminder")` for the followup command. Declare a unique local command starting with a lowercase letter, using lowercase letters, digits, dashes or underscores. The person types `/` in your chat and picks `/followup:milo`, then adds the customer.
- `tests/<suite>.luau` exercises the program with `require("heiko").test`. Test a case that should wake you and a case that should stay quiet.
- Keep an `inbox = {message = true}` trigger to hear other agents after installing a program. Keep any other behavior the person still needs.

| Wake when                  | Trigger                                                                             |
| -------------------------- | ----------------------------------------------------------------------------------- |
| Every hour                 | `hourly = {every = "1h"}`                                                           |
| Monday at 09:00 local time | `weekly = {at = "09:00", days = {"Mon"}}`                                           |
| Someone sends /digest:milo | `digest = {command = "digest", hint = "<topic>"}`                                   |
| A granted resource changes | `repo = {mcp = {server = "ci", uri = "builds://main"}}`                             |
| A poll finds new work      | `build = {poll = {tool = "mcp__ci__checks", args = {}}, every = "15m", key = "id"}` |

Use the actual tool name, arguments and result shape of a granted server. A program cannot add permissions.

## Remind the person when records need attention

Publish the `customers` app first. Load `tools.skill_example({name = "heiko-agents", example = "due-follow-ups"})` for an optional program that checks every 15 minutes. When a follow-up is due or overdue, the person gets one notice per local day. Marking a follow-up done clears its date. The notice includes only a count.

Merge the poll into your existing `agent.luau`. Keep the message handler, schedules, commands and tests. Both examples use `programs/follow-up-reminder.luau` for different purposes.

- In a fresh workspace, copy the example module at that path and add `followup = require("follow-up-reminder")` to the triggers.
- When extending the `program_guide` starter, keep its command at that path. Copy the example’s poll to `programs/due-follow-ups.luau` and add `followup = require("due-follow-ups")` alongside `reminder`.

Include the example’s `tests/follow-ups.luau`, then save, test and publish. Check triggers by name in tests so a new trigger can sort before existing ones.

- `poll = {app = "customers"}` reads a published app. It supplies `{data = ..., today = "YYYY-MM-DD"}` with the current saved records and local date. When you test or publish a program, Heiko tries the callback on a copy of the current records without sending a notification or marking any item as seen. Test empty and populated data in your own suites.
- Any poll can use `notify(snapshot)` to send a notice directly without waking you. Return `nil` to stay quiet or `{key = snapshot.today, text = "..."}` to send on the first occurrence, even on the first poll. Both strings must be nonempty. The key may contain up to 256 bytes and the text up to 4,000 characters. Heiko remembers the latest 10,000 keys. Test with `local agent = t.agent({})` and `agent:notice("followup", snapshot)`, which returns the text or `nil` for silent or repeated results.
- Omit trigger fields `items` and `key` when using `notify`. To wake yourself for new app records, supply `items(snapshot)` and a stable `key` instead. The first poll establishes a baseline. Later polls wake you for new keys.

## Follow GitHub workflows, issues, pull requests, and releases

In your own chat, check `tools.agent_repositories({}).github` (read-granted remotes) and `github_grants` (per-repo `read`, `issues_write`, `actions_write` flags). If a repository is missing, ask the person to turn on the needed switches under **Agent settings → GitHub**. These grants are separate from local checkout access.

In scripts, use the built-in `github` global directly (`github.issues.*`, `github.pulls.*`, `github.actions.*`, `github.repos.*`, `github.search.*`). For example, `github.actions.runs(repo, {workflow = "ci.yml", branch = "main", limit = 5})` lists recent workflow runs and `github.actions.job_logs(repo, job_id, {tail_lines = 120})` fetches tailed logs (with oversized logs spilled to an artifact).

For persistent triggers, load an example with `tools.skill_example({name = "heiko-agents", example = ...})`: `pr-checks` (single PR checks), `ci-watch` (failing workflow runs on a branch), or `issue-watch` (new labeled issues).

- `poll = {github = {repo = "acme/widgets", kind = "workflow_runs", workflow = "ci.yml", branch = "main", status = "completed"}}` supplies `{repo, runs = {...}}`.
- `poll = {github = {repo = "acme/widgets", kind = "issues", state = "open", labels = {"bug"}}}` supplies `{repo, issues = {...}}`.
- `poll = {github = {repo = "acme/widgets", kind = "pulls", state = "open", base = "main"}}` supplies `{repo, pulls = {...}}`.
- `poll = {github = {repo = "acme/widgets", kind = "releases"}}` supplies `{repo, releases = {...}}`.
- Single-item polls also work: `kind = "pull"` with `number` supplies `repo`, `number`, `state`, `head_sha`, `mergeable`, `review` and `checks`; `kind = "issue"` with `number` supplies `repo`, `number`, `title`, `body`, `state` and `url`.

Use synthetic snapshots in tests. Offline tests need no grant. Program test and publish check the grant without contacting GitHub. Each scheduled read checks access again.

## Check for new failures

For a scheduled MCP check, read [checks](references/checks.md). It shows how to test the `checks` example and revise a running schedule.
