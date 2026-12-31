# 0091 · Named agents own their workspaces

- Implemented for the desktop host and paired client, 2026-12-29.
- Revises the agent lifecycle in [0037](0037-agents.md), the project
  ownership model in [0076](0076-projects-own-runs-and-workspaces.md)
  and the tracker boundary in [0087](0087-issues-are-github-issues.md).

## Decision

A person has a personal workspace. Each registered agent owns an inbox,
an issue tracker, a memory brief, skills and a folder for editable code.
A session can finish without retiring its owner. A checkout belongs to
a specific piece of work. Neither a repository nor a running chat is
required to create an agent, run a timer or publish an app.

When the person opens **Agent settings → Open workspace folder** on the
desktop, Heiko resolves the current name using the registered identity.
A workspace with two triggers and a customer tracker could look like this.

```text
milo/
├── agent.luau
├── memory/
│   └── context.md
├── skills/
│   └── triage/
│       └── SKILL.md
├── programs/
│   ├── morning-briefing.luau
│   └── follow-up-reminder.luau
└── apps/
    └── customers/
        ├── app.luau
        ├── customers.luau
        ├── pipeline.luau
        ├── follow-ups.luau
        └── tests/
            └── pipeline.luau
```

The [roster](../../crates/plugins/heiko-agents/src/roster/address.rs)
creates `agent.luau` and the four empty folders. The person can open
`workspaces/milo`. The host uses `homes/<agent-id>`, so a new agent
taking an old name starts fresh. A rename changes the link. Host file
operations open directories relative to trusted handles and refuse
redirected source files. Secrets, live app records, grants and inbox
state stay outside the editable tree.

## What code can do

| Location        | Entry and authority                                                                                                                                                                                                            |
| --------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Agent root      | `agent.luau` loads modules from `programs/`. Its optional `tests/` sits next to `programs/`. The program can declare triggers within the owner's grants. A timer can leave a notice without starting a model turn.             |
| `apps/<id>/`    | `app.luau` loads sibling modules and has its own `tests/`. The host calls the app with structured data and a clock. An app returns a view, updated records or an export. It cannot call arbitrary tools or open files.         |
| Ordinary plugin | [Plugin packages](0051-luau-plugins-are-packages.md) keep `heiko.toml` and `src/plugin.luau`. The host supplies their declared hooks and services. A file in an agent workspace cannot install a plugin or grant a connection. |

A named agent can use its assigned tools between app edits. The person
controls MCP access in settings. For example, the agent can check a
service and decide whether to send a reminder. An app button by itself
has no access to those credentials.

A [program](../../crates/plugins/heiko-agents/src/registry/triggers.rs)
can react to a schedule, command, peer message or granted MCP resource.
It can poll a granted MCP tool, a GitHub issue or pull request in an
authorized repository, or its own published app. All of these triggers
come from the saved program.

## Session authority and delivery

The host records the [origin](../../crates/heiko-identity/src/lib.rs) when
opening a session. Personal work can include a checkout. For a named
agent, the saved Inbox, a direct chat and work on a checkout have distinct
origins. Only an agent checkout can carry a delegation, which identifies
both the issue and the repository grant. Resuming a session preserves
its origin even after the person switches workspaces.

Before starting an automatic Inbox turn the host claims the run, prepares
it and [checks the pending delivery](../../crates/plugins/heiko-agents/src/agents.rs)
against the agent, conversation, pause setting and current daily usage.
A stale usage display cannot authorize a turn. While delivery is blocked,
a missing receipt is checked again within five seconds. Resuming delivery
or restarting the host allows an immediate check.

## Choosing a model

The saved Inbox follows the agent’s model settings. Other chats can use
their own composer choices. An agent can run a timer or render an app
without making a model request.

For Luau plugins that declare `uses.infer`, open **Models and accounts**
and find **App & plugin models** under **Accounts**. A plugin follows
the app until you choose **Off** or a specific model for that plugin.
**App default** removes that override. **Automatic** lets
each plugin use its own requested model or tier.

For example, you can turn off background inference at the app level
and enable just one plugin by picking a model for it. If the pinned
model disappears from the live catalog or more than one provider offers
its ID, the plugin receives an error. The saved choice stays in place.

## Checking saved records

A program can poll a published app owned by the same agent. For
`poll = {app = "customers"}`, the host gives the trigger a snapshot of
the app’s saved data and the local date (`data` and `today`). The trigger
cannot change the records or read another agent’s app through this poll.

The optional [due-follow-ups example](../../plugins/heiko-skills/skills/heiko-agents/examples/due-follow-ups/)
checks every 15 minutes. Its `notify(snapshot)` returns `nil` when nothing
is due. Otherwise it returns a count in `text` and uses `today` as the
`key`. The host saves the key and Inbox notice together, even on the first
check, and skips repeated keys. Neither checking nor delivery needs
inference.

## Testing a workspace

Run `heiko test milo` on an extracted folder, or `heiko test milo/apps/customers`
on one app. The command uses the [same compiler and tests](../../crates/plugins/heiko-agents/src/registry/workspace/offline.rs)
as the host. Each app runs its own `init` and renders its first view. The full
workspace check also runs each local app poll against the corresponding
initial records. A missing app or a callback that expects a different record
shape fails the check. Put suites directly in their respective `tests/`
folders. The loader reports unsupported subfolders and linked sources.

In a registered workspace, `program_test` and `program_publish` use a snapshot
of the owner's **current** app records. A check cannot post a notice, update
which items have been seen, or contact a remote service. Future records and
external responses can still differ, so write tests for those cases.

## Publishing an edit

1. Read the files with `workspace_read`. The returned `revision` binds
   these exact files to the current agent, folder and code activation.
   An incomplete local edit stays available for repair.
2. Edit `draft.files` and call `workspace_save(draft)`. A concurrent edit
   or another activation requires a new read. Saving leaves live code alone.
3. Pass `saved.revision` to `app_test` or `program_test`. For unchanged
   files, use `draft.revision` directly. The host reopens those files and
   [parses the layout](../../crates/heiko-ui-plugin/src/agents/authored.rs)
   before compiling. An app must render against a copy of current records.
4. Call `app_publish` or `program_publish` with the same revision.
   Publication repeats the tests, archives those bytes, and checks both
   the draft and active code under the owner's lock. A failed check leaves
   the selection and the draft intact.

```luau
local draft = tools.workspace_read({app = "customers"})
draft.files["pipeline.luau"] = source
local saved = tools.workspace_save(draft)
local report = tools.app_test(saved.revision)
assert(#report.tests > 0)
return tools.app_publish(saved.revision)
```

A record edit or daily refresh changes the view version and leaves the
draft revision intact. If the view changes during publication, the host
tries the same source against the newer data, up to three attempts in
total. A newer code activation invalidates the draft, including a return
to identical code after a rollback.

A program that polls an app is tested against a particular view of its
records. If that view changes before activation, publication stops. Retry
publication to test against the new view.

The [client](../../crates/plugins/heiko-agents/src/ui/apps/session.rs)
keeps selection and pending operations per window and installation.
Tabs come from the published view. An editor shared by several records
sets a stable `record` key. The host resolves a click against the exact
version and page the person saw. Accepted edits commit data and view
together. When another device replaces the form, a person can review
or discard displaced edits separately from the current fields.

A code rollback uses current records and can fail if the earlier
program cannot render them. It does not restore a database backup.

## Starting a checkout from the Inbox

An agent starts with no repository grants. After creating it, the person
can select registered repositories under **Agent settings → Repositories**.
A checkout grant belongs to one agent identity and one repository
registration. Renaming the agent preserves access. Removing the listing
retires its local, publish and merge grants, even if the person later
adds the same folder. Existing sessions keep their checkout.

For a GitHub repository without local access, the registered Inbox can
call `agent_request_repository` with the full `owner/repo` name. The
[host](../../crates/heiko-ui/src/host/conversations.rs) records the target
and delegation depth in a persistent request. Identical pending requests
return the same notice ID. Only the person's [approval](../../crates/heiko-ui/src/host/repos.rs)
can clone an unlisted repository or grant access to an existing registration
at the recorded version. GitHub read, publish and merge grants stay unchanged.
The [answer](../../crates/plugins/heiko-agents/src/agents/talk.rs) returns
to the Inbox with that ID and status `declined` or `granted`. A grant
includes the local repository ID and name. Starting work is a separate step.
The checkout grant uses the notice ID as its receipt. If the app stops
after saving the grant but before delivering the answer, retrying the
decision delivers the recorded result. Revoking access removes the receipt.
A later grant in settings or a new listing cannot satisfy the old request.

Only the agent's registered Inbox can start a separate change with
`agent_change`. The [host](../../crates/heiko-ui/src/host/issues.rs)
checks the agent's local issue, current allowance, pause state and
repository grant. Each issue starts at most one change in one repository.
The change works under the same agent identity. The host saves a watch
before starting it. On completion, the host retires the watch and queues
one result for the Inbox in a single write. Reopening the checkout saves
any pending result before a new answer can replace it. A paused Inbox
keeps the result for later. The checkout and result both carry the
request's delegation depth.

A person can also start work from **Set up run** on a ready issue and
choose a checkout just for that run. Both paths can run commands there
([0094](0094-every-conversation-is-with-an-agent.md)). Neither grants
GitHub credentials. The person can [publish from Review](../reference/vcs.md#pull-requests).

## Reading GitHub

In **Agent settings → GitHub reads**, the person grants access to an
[owner and repository name](../../crates/heiko-ui-plugin/src/forge.rs)
such as `acme/widgets`. A clone can suggest a name. The agent can also
read a remote that nobody has cloned. Removing a local checkout leaves
this [read grant](../../crates/heiko-ui-plugin/src/agents/work/github_reads.rs)
in place. Turn off **Read GitHub** to revoke it.

Each grant has its own identity. A stale phone cannot revoke a replacement
grant. Revoking access during a request prevents the host from delivering
its result, even if the person grants access again before the reply arrives.

The [host](../../crates/heiko-ui/src/host/github.rs) accepts a specific
issue or pull request number from the agent's running Inbox or from
its program. The caller comes from the host. It pins one forge for
the request and checks the same grant before dispatch and before
returning data. The [Luau provider](../../crates/plugins/heiko-luau-plugins/src/slots.rs)
must match the bundled GitHub package. Picking a personal replacement
cannot transfer grants to its code. Publication and retries also stay
with the forge that supplied the checkout.

The response exposes issue content or PR status, including checks.
The agent never receives the sign-in token or
transport diagnostics. External issue text is untrusted input.

The [PR checks example](../../plugins/heiko-skills/skills/heiko-agents/examples/pr-checks/)
uses synthetic responses in tests. Testing, publishing and reverting a
program check current grants locally. While Heiko runs, each poll asks
the host again. A denied read cannot mark items as seen or send a notice.
The agent page and `program_read` share the next check time, delivery
mode and any error, without raw service responses or script errors.

## Publishing an agent’s change

For requested work, the [host](../../crates/heiko-ui/src/host/agent_pull.rs)
resolves the running Inbox’s own `agent_change` issue to the original run.
It checks the same checkout grant and the selected GitHub grant again
before remote writes through the built-in connection. **Open pull requests**
permits preparation and publication of one exact proposal, with no reviewers
or automatic updates. **Merge pull requests** permits only a squash merge.
The [GitHub adapter](../../plugins/heiko-github/src/github.luau) matches
both branches, repositories and the published commit. It checks the
[current review](https://docs.github.com/en/rest/pulls/reviews#list-reviews-for-a-pull-request)
against the commit and [reviewer access](https://docs.github.com/en/rest/collaborators/collaborators#get-repository-permissions-for-a-user).
It combines check runs with [commit statuses](https://docs.github.com/en/rest/commits/statuses#get-the-combined-status-for-a-specific-reference).
The host rechecks the waiting turn and its grants before sending the
[merge request with the expected head](https://docs.github.com/en/rest/pulls/pulls#merge-a-pull-request).
A remote operation already submitted can finish after cancellation.

## Delegating a change

Transient inference can help an agent reason about a change. To give
work to another agent, send a local issue with `agent_handoff`. A
sender-chosen key makes delivery retryable. The receiving tracker owns
the issue. A local tracker and GitHub each keep their own identifiers.
For an ordinary issue the assignee returns one result with `agent_reply`.
The original request routes the reply across renames. The sender can
retrieve the result with `agent_receipt`. The reply leaves the issue's
status under the assignee's control.

Sharing an app in a handoff grants the assignee the selected revision's
source and tests. Build examples with synthetic fixtures. Anything
embedded in source travels with it. The assignee can propose a change
against empty data. Only the owner can test it against the real records
and publish it. The owner reads `app_review`, checks `outdated` and merges
the proposed files into the current workspace draft before saving it.
The [app skill](../../plugins/heiko-skills/skills/heiko-apps/SKILL.md)
shows the tools and their arguments.

## Exercising the lifecycle

The [Host tests](../../crates/heiko-host-app/tests/host/team.rs) exercise the real
Inbox using a scripted model. To try the [two-session model exercise](../../crates/plugins/heiko-agents/tests/agents/live.rs),
point `HEIKO_LIVE_CHATGPT_DIR` at a signed-in Heiko ChatGPT store. This
uses plan capacity. It creates a disposable agent with only local app
authoring access, asks for a customer tracker, then asks for a Pipeline
page and a CSV export. The fixture uses synthetic data. Set
`HEIKO_LIVE_OUTPUT_DIR` to an empty private directory to inspect both
revisions.

```sh
cargo test -p heiko-agents --test tests agents::live::build_an_app -- --ignored --exact --nocapture
```

The [checkout exercise](../../crates/heiko-host-app/tests/host/team/live.rs)
runs in the normal test suite with a scripted model and a disposable
Git remote on disk. It starts with no checkout, asks Milo for a change
in plain language and approves one matching request. It checks the
permission, issue, file contents, commit, clean tree and Inbox reply.
The remote stays unchanged. To run the same exercise against a real
model, use the opt-in account above and keep the sign-in valid for the
duration of the test. Set `HEIKO_LIVE_MODEL` to select the model for
either exercise.

```sh
cargo test -p heiko --test tests host::team::live::milo_commits_a_requested_change_and_reports_back_to_the_inbox -- --ignored --exact
```
