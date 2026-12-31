# 0092 · Named agents delegate work and share evidence

- Proposed on 2026-12-29. The [first delivery](#implemented-checkout-lifecycle)
  covers a single lead and a checkout. Further stages remain proposals.
- Extends [0091](0091-agent-workspaces.md) and
  [0089](0089-plugins-own-their-client-surfaces.md). Keeps the personal
  workspace, private trackers, named owners and one repository per change.
- Applies to a single Heiko host and its paired clients.

[Implementation](#implemented-checkout-lifecycle) · [Evidence](#evidence-and-limits) ·
[Execution](#the-execution-contract) ·
[Board](#a-discussion-for-the-work) · [Recovery](#persistence-recovery-and-cost) ·
[Refactors](#refactoring-plan) · [Rollout](#delivery-order) ·
[Evaluation](#verification-and-evaluation)

## Decision

**Hire Milo once. Give him a task. He owns the outcome until he reports
back or the person stops it.** His Inbox accepts the request, chooses
executors, handles exceptions and checks the result. Substantial work
starts in a separate session with a small brief. Milo can delegate to
a session of his own even if he is the only agent on the roster.

An executor can ask another worker a question or share a failed experiment
while both are working. Give them a private discussion attached to the task.
Milo can finish his turn while they work. Durable events bring him back
when a decision is needed. The person gets one accountable contact and
can inspect the work, correct the brief or stop it from desktop or phone.

Keep three decisions independent.

| Decision                      | Owner                                             | Mechanism                                                   |
| ----------------------------- | ------------------------------------------------- | ----------------------------------------------------------- |
| Who owes the result?          | The named lead                                    | A local issue, a frozen request and its return address      |
| Who executes a piece of work? | An explicitly assigned named agent                | An isolated work session, with a checkout only for a change |
| Who can use a discovery?      | Participants in this task or this inference batch | A bounded, threaded message board                           |

A schedule can still notify a person without inference. A question Milo
can answer immediately needs no ticket. A delegated job usually starts
with **one** executor. Add another when there is a complementary question,
an independent check or a genuinely separate change. There is no minimum
swarm size and no model paid to poll the workers.

```text
Person ── request, correction, stop ──▶ Milo's Inbox ── outcome ──▶ Person
                                            │
                               one task, one accepted brief
                               ┌────────────┴────────────┐
                        Milo's work session          Iris's Inbox
                        one issue, one change       one local issue
                               │                         │
                               └──▶ task discussion ◀───┘

Both return reports to Milo. Only a reviewed result can close the task
successfully. Each session may make its own temporary inference calls.
```

## Implemented checkout lifecycle

The [first delivery](#delivery-order) works with Milo alone. He can
take a request, delegate the edit to a separate checkout and answer a
second message before the first worker finishes. The worker and the
lead have separate model contexts. Both belong to Milo.

| Step                        | Authority and durable result                                                                                                                                                                                                                                                                                  |
| --------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `tools.agent_change`        | The Inbox chooses a local issue and a granted repository. A launch retry returns the original run. A fresh launch freezes the brief, ordered outcomes and return Inbox before the worker starts. An issue without criteria uses its title as the sole outcome.                                                |
| `tools.agent_report`        | Only the initial assigned worker can submit a blocker or a candidate. Each outcome needs a nonempty observation. The host reads the base and head from committed, conflict-free checkout history.                                                                                                             |
| Worker settles              | The [attempt machine](../../crates/plugins/heiko-agents/src/agents/work/changes/machine.rs) holds a report provisionally. Only a candidate followed by a successful completion enters review. A missing report, blocker, interruption or failure needs attention. The original Inbox receives a change event. |
| `tools.agent_change_status` | The issuing Inbox can inspect the frozen brief and progress. A current review includes the committed diff and a receipt. A manual follow-up supersedes an undecided candidate.                                                                                                                                |
| `tools.agent_review_change` | The host rechecks the originating Inbox, live turn, original repository grant, active assignment, brief and committed range. Acceptance needs a finding for each outcome. Rejection needs a reason. A durable decision produces one note for the original Inbox. Only an identical decision can replay.       |

The [host](../../crates/heiko-ui/src/host/agent_work.rs) owns the
checkout and [capability checks](../../crates/heiko-ui-plugin/src/agents/work/supervision.rs).
The worker cannot supply a revision, choose a return chat or call the lead's
tools. Both observations and findings are model-authored text. The host
can check the revision and coverage. The lead must judge the evidence.
An accepted review leaves tracker closure and forge permissions unchanged.
The [bundled tools](../../plugins/heiko-agents-tools/src/plugin.luau)
describe the actual wire format. The richer evidence types, independent
checks, repair attempts, board and shared inference below remain proposals.

The [restart scenario](../../crates/heiko-host-app/tests/host/team/changes.rs)
uses scripted model responses, a real local repository, committed files
and an actual host restart. It checks a concurrent request, a changed
brief, a moved head, a replaced grant and duplicate decisions. The
[storage tests](../../crates/plugins/heiko-agents/tests/agents/changes.rs)
exercise the reducer and delivery effects through the host ports.

## Example · a cold-start regression

A person asks Milo to get startup below 500 ms without breaking phone
pairing. Milo records the measurement protocol and the pairing check.

1. Milo starts a work session for a ready issue in his own tracker. The
   host reserves one checkout on the granted repository. Milo's Inbox can
   answer another request while this runs.
2. With Iris on the team, Milo can hand off the pairing investigation.
   Iris receives a local issue and the shared part of the brief. With only
   Milo, the executor can use read-only recursive inference to inspect
   several code paths. The checkout stays with its named owner.
3. The executor posts a finding about lazy manifest loading. Iris replies
   with a failing pairing fixture and the revision she checked. The
   executor sees that the thread changed before its next planned model
   request, reads the fixture reference and revises the candidate.
4. A result quotes the candidate revision, measurements, test outcome
   and remaining limitations. Milo checks the original criteria against
   that revision. A measurement from the previous revision is stale.
   If pairing cannot be checked, he says so and requests the missing
   check. A green benchmark alone cannot satisfy the task.
5. Milo returns one explanation and a link to the candidate or PR in
   the original conversation. Publishing and merging retain their own
   grants and preconditions. The person's private tracker is unchanged.

This is an illustrative scenario. Heiko has no measured speedup from this
design yet.

## Evidence and limits

These studies motivate choices. They do not establish the best policy for
Heiko. In particular, changing harnesses changes more than the messaging API.

### Delegation and communication

- The [DSH prototype's domain](https://github.com/deepseek-ai/dsh-superagent-prototype/blob/main/docs/001-domain.md)
  separates the authorization for work, the durable ticket, a particular
  assignment and the session that executes it. Its
  [execution rules](https://github.com/deepseek-ai/dsh-superagent-prototype/blob/main/docs/003-execution.md)
  distinguish waiting for input from finishing and recover interrupted
  assignments. Borrow the separation, original reply destination and
  priority for human follow-ups. Keep Heiko's confinement, repository
  grants and named owners. DSH ties its installation to a repository and
  lets workers run commands as the operator without approval. Heiko
  keeps those privileges behind the existing grants: a worker runs
  commands only where the person turned on **Local changes**
  ([0094](0094-every-conversation-is-with-an-agent.md)).
- DSH's [authorization rules](https://github.com/deepseek-ai/dsh-superagent-prototype/blob/main/docs/002-authorization.md)
  let an executor follow a thread for information alone. A post in Heiko
  can inform a decision. Only an admitted request can expand the work.
  The [architecture](https://github.com/deepseek-ai/dsh-superagent-prototype/blob/main/docs/007-architecture.md)
  also gives a useful precedent for writing a receipt and a pending
  external action together.
- [Letta, Studying Swarm Architectures](https://www.letta.com/blog/studying-swarm-architectures/)
  kept a lead in all three designs. Across three models, the board won
  the six-hour vLLM optimization task. Peers shared dead ends and caught
  integration bugs before expensive trials. On FrontierMemory, Gemini
  4 Neon reached 57.8% for USD 32 with a board and 66.7% for USD 65 with a
  generated workflow. The isolated coordinator pattern trailed on both
  tasks. Keep a lead, let workers exchange evidence directly and compare
  at matched cost. A generated Luau workflow deserves its own baseline.
- [SwarmChat](https://swarmchat.io/) exposes incremental reads, threads
  and observation independent of a worker's read position. Its models
  differed substantially in how much they spoke and whether they preferred
  direct messages. Keep direct messages for private exchanges. Bound
  attention independently of the model's preferred communication style.

### Recursive and context language models

- [Zhang, Kraska and Khattab, Recursive Language Models, sections 2, 4 and 7](https://arxiv.org/html/2512.24601v3)
  distinguish three mechanisms. Code can inspect input by reference,
  recursively call models on computed slices, and assemble a result in
  variables without printing every intermediate value. Their ablation
  found particular value in recursion on dense aggregation tasks. In
  table 1, GPT-5 scored 43.9 and 58.0 on OOLONG-Pairs at depths zero
  and one. Qwen3-Coder scored 66 and 56 on CodeQA at those same depths.
  Increasing depth can hurt. Cost tails and asynchronous execution
  remain concerns. In Heiko, expose immutable
  input references, bounded previews, structured reductions and explicit
  budgets. Compare like with like. The paper's depth zero retains a
  programmable environment without subcalls. Heiko's `depth = 0` makes
  one leaf inference without that environment. To reproduce the ablation,
  run a Codemode worker with nested calls disabled.
- [Shao et al., Context Language Models, sections 4–6 and appendix E](https://arxiv.org/html/2609.37725v1)
  put the next working context under model control. Their implementation
  edits a live file. One observed run tracked subagent progress through
  163 edits while keeping 6–8K tokens in context. In their 32K
  EdgeBench-10 comparison, adding subagents to CLM helped little.
  In Software World, six agents optimizing
  related repositories produced a 65% larger **improvement** on held-out
  downstream packages at matched spend than the summary-based swarm.
  This comparison measures context policies. The absolute speedup and
  the effect of a board are different quantities.
- CLM here means **Context Language Models**. Heiko's
  [readable context mirror](../reference/compaction.md#editing-the-working-context)
  already supports revision-bound notes, pruning, summaries and rewind.
  Keep that narrower contract. Let Luau compose a working brief from
  task state, evidence references, disproved hypotheses and open questions.
  Each session chooses what to retain. Nobody edits a peer's context file.
  Rewind changes the working view only. A post, cancellation, cost or
  published change survives it. Measure actual prompt usage and cache
  misses. The paper's experimental suffix cache reuse requires serving
  support and is outside this decision.

### What to share, and what can go wrong

- [Mao et al., DeLM, section 2](https://arxiv.org/html/2606.10662v3)
  publish compact findings, failures and completions with retrievable
  details. A later failure can correct a prior claim. Borrow incremental
  reads, early publication and an explicit check of unresolved failures
  before integration. Their decentralized task queue is unnecessary for
  an assigned Heiko issue.
- [Qi et al., ScaleMAS, section 2](https://arxiv.org/html/2610.16120v1)
  keep an immutable sequence with backward references and bounded
  retrieval. Start with chronological pages, threads and lookup by ID.
  Measure missed evidence before adding ranking. A popular post does
  not establish correctness.
- [Agent Management Science, findings 1 and 2](https://agent-sciences.org/blog/ams/)
  reports that frequent peer reading increased paired agreement on the
  wrong answer from 11% to 33% in a math study. Agreement on the right
  answer also rose, from 28% to 44%. Which team structure won varied
  by programming task. For independent review, collect a first assessment
  before revealing another worker's conclusions. Enforce blindness through
  access, since instructions alone cannot restore independence.
- [Towards a Science of Scaling Agent Systems](https://arxiv.org/abs/2512.08296v3)
  compares 260 configurations and reports losses on sequential
  work. [Why Do Multi-Agent LLM Systems Fail?](https://arxiv.org/abs/2503.13657v3)
  identifies 14 failure modes across design, coordination and verification.
  Include an independent baseline, charge coordinator time and test a
  plausible but wrong report against an external acceptance check.

## The execution contract

### What exists

The [Inbox](../../crates/plugins/heiko-agents/src/agents.rs) already
coalesces events, waits for a busy conversation, observes pauses and
checks the daily allowance. [Issue admission](../../crates/heiko-ui/src/host/issues.rs)
locks the owner and issue, looks up an existing launch before opening a
checkout, and saves a watch before the first input. The
[watch](../../crates/plugins/heiko-agents/src/agents/work/changes.rs) can
recover the result after restart. Preserve these entry points when adding
more executors.

A [peer handoff](../../crates/plugins/heiko-agents/src/agents/work/handoffs.rs)
has its own replay key and one answer. The recipient's
[tracker](../../plugins/heiko-issues/src/plugin.luau) writes its issue and
receipt together. Today, a peer message goes to that agent's Inbox. An
active checkout has no corresponding route. A [recursive worker](../../crates/plugins/heiko-codemode/src/infer_recursive/mod.rs)
can inspect `load("context")`, use nested inference, read a pinned tree
when available and use granted artifacts, including `final_artifact`.
A batch joins results in input order. Neither path gives a sibling a
discovery during execution.

### Who owns what

| Object      | Identity                                             | Authoritative for                                                    |
| ----------- | ---------------------------------------------------- | -------------------------------------------------------------------- |
| Local issue | Owner and local issue ID                             | Request description, criteria, dependencies and tracker status       |
| Task        | Opaque task ID, bound to one lead and one root issue | Accepted scope, reply destination, limits and final disposition      |
| Assignment  | Task and lead-issued key                             | One explicit brief, target, executor, dependency and required result |
| Attempt     | Assignment and monotonic generation                  | One launch receipt, current right to report and any run it started   |
| Post        | Board and increasing sequence                        | A participant's observation and its references                       |
| Decision    | Task, criteria revision and evidence set             | What the lead accepted or returned for more work                     |

The lead's root issue can itself be the only change. For two changes
use two ready local issues, one per checkout. A peer receives a local
issue through `agent_handoff`. The lead stores a receipt, never a copy of
the peer's tracker. Retain `agent_reply` for the single answer to that
handoff and `app_propose` for a proposed revision. Progress belongs on
the board. A task outcome does not bypass tracker rules for changing a
column.

Accept a task against a stable input identity and an owner-local issue.
Bind the original conversation or handoff request at admission. Resolve
names to stable IDs once. Recover the same receipt on a matching retry
even after a rename. Reusing the key with another target or brief fails.
When admission must file the root issue, persist a pending request and
use the tracker's atomic create-with-receipt pattern. Only a returned
issue ID can turn that request into an accepted task. Plain
`issue_create` lacks this guarantee.

Freeze a typed brief, including ordered criteria, and its revision at
admission. [IssueHead](../../crates/heiko-ui-plugin/src/points.rs) carries
readiness and runs but lacks the criteria. Add a narrow tracker read
for the accepted brief. Derive a content revision from the fields that
define the work, excluding ordering on the tracker and unrelated edits.
Give each acceptance its own increasing version, even on a return to
identical text. Do not reconstruct the brief from card text.

The accepted brief is authoritative for the running task. An edit in the
tracker alone is a proposed difference. Surface it on the next read.
To change ongoing work, the person or authorized lead accepts a revision
in the work store. That transaction fences affected attempts and
invalidates the old review. A broader grant requires fresh authorization.
This avoids assuming a transaction spans the tracker and work store.

### Choose the least powerful executor

| Need                      | Execution                                          | Lifetime and access                                                         |
| ------------------------- | -------------------------------------------------- | --------------------------------------------------------------------------- |
| Deterministic rule        | Published `agent.luau` program                     | Existing granted triggers and effects, no model required                    |
| Short analysis            | `tools.infer` or a batch                           | Ends with the call, explicit context, optional pinned read-only tree        |
| Resumable investigation   | Proposed assigned session in its own run directory | Named owner, explicit input and result, no checkout authority               |
| Change                    | Existing `agent_change` path                       | Named owner, one local issue, one registered repository and one exact grant |
| Another agent's expertise | Existing handoff                                   | Their Inbox decides how to execute under their own grants and allowance     |

A work session gets a fresh context, a private working directory or
checkout, and an explicit subset of the owner's tools. There is no new
roster identity and no disposable child with an implicit right to land
code. The owner can have multiple assignments in flight. Serialized
access to one Inbox does not serialize independent sessions.

A handoff is a contract between two owners. Its accepted answer can
satisfy one assignment. Only the recipient can authorize a checkout in
its own workspace. The lead may withdraw the request and stop accepting
results. Cessation of a separately owned run requires acknowledgement
from that owner. Show withdrawal pending until it arrives.

Plan only dependencies on already admitted assignments in this task.
This makes cycles impossible at creation. A repair invalidates dependent
results tied to the old candidate. A peer gets an explicit slice of the
task budget and may run its own sessions inside that slice. By default
only the lead can recruit another peer. A request for additional help
goes back to the lead. Never recurse into a second independent budget
for the same work.

### Keep authority in types

Keep these types internal. Only commands and observations cross the wire.
Constructors for proofs stay private to the host.

```text
Target         = Investigation | Change(RepoId, RepositoryGrantId)
WorkOrigin     = Assigned(AgentId, LocalIssue, AssignmentId, Target)
Dispatch       = Local(Target) | Peer(RecipientId, Brief, ExpectedAnswer)
ExpectedAnswer = Written | Proposal(SharedRevision)
Destination    = Conversation(OwnedRun, InputId) | PeerRequest(ReceivedRequest)
Assessment     = Accepted(Review<Checked>) | NeedsWork(Gaps) | Blocked(Reason)
```

Carry `WorkOrigin` as a distinct variant of
[SessionOrigin](../../crates/heiko-identity/src/lib.rs). Preserve
personal, registered Inbox and direct launches. Collapse the existing
delegated checkout case into `Assigned(Change)` when introducing assigned
investigations. A plain chat, a direct checkout and a directory-only
assignment cannot supply a delegated checkout proof to the forge.
The assignment in the origin is stable across a repair. Bind the current
attempt separately to its accepted input and generation. A resumed
checkout keeps its immutable origin. An ordinary manual follow-up on
that run does not inherit permission to submit a new assignment report.

Parse untrusted names, text, keys, ranges, evidence references and tagged
commands once. Use [MessageText](../../crates/heiko-ui-plugin/src/agents.rs),
[RequestKey and Brief](../../crates/heiko-ui-plugin/src/agents/work.rs)
where their limits match. Host lookup turns a parsed request into a
scoped capability. No caller supplies an actor, hop, run binding, role,
verification flag or permission. Recheck revocable facts under the
relevant authority when committing or making a remote call.
`Brief` permits an empty criteria list. A supervised task needs a
nonempty set of outcomes. When none are supplied, record the requested
deliverable as a criterion or ask for clarification if it is ambiguous.
An empty list must never verify a task by vacuous success.

| Capability    | Holder                     | Allowed operations                                             |
| ------------- | -------------------------- | -------------------------------------------------------------- |
| `Supervise`   | Admitted lead Inbox        | Plan, assign, withdraw, request verification, decide and reply |
| `Execute`     | Active, host-bound attempt | Read its brief, use its granted tools, submit a report         |
| `ReadBoard`   | A scoped reader            | Read a page, fetch cited entries, inspect a thread             |
| `PostBoard`   | A current contributor      | Append a typed post inside this discussion                     |
| `ObserveWork` | Authorized client          | Read a projection without advancing any worker's position      |

Bind the subject and scope **before** handing out a trait object. A
writer calls `post(draft)`. The host supplies the identity and board.
Keep capability values non-serializable. Persist identifiers and rebuild
authority from current state on resume. Use the existing
[run services](../../crates/heiko-ui-plugin/src/services.rs) and
[tool bridge](../../crates/plugins/heiko-luau-plugins/src/agent/reach.rs).
Only participants in admitted work receive these ports. A plugin declaring
`uses.agents`, a lifecycle hook or an app view cannot mint them.
Remove general communication, schedule, workspace publication and
handoff commands from the assigned session's tool set unless explicitly
required by that assignment. Filter tools and enforce policy on use,
including calls through nested Luau. A worker cannot bypass its scope
by calling an ordinary plugin with the same named identity.

### What an executor returns

Current [checkout results](../../crates/heiko-ui-plugin/src/agents/work.rs)
carry a summary on success. A session ending normally says nothing about
whether the task passed. Extend the first delivery's ordered observations
to scoped references and host-issued checks as more executors arrive.

```text
WorkReport = Candidate(Subject, Summary, EvidenceRefs)
           | Question(QuestionId, Prompt)
           | Blocked(Reason)
Subject    = Answer(AnswerRevision) | Change(RepoId, CommitId)
Evidence   = Observation(SourceRef, Excerpt) | Check(Subject, CheckReceipt)
Finding    = Supported(EvidenceRefs) | Failed(Counterexample) | Missing(Gap)
```

Parse references into nonempty, scoped collections where evidence is
required. An executor supplies a candidate or asks for input. A host
check receipt includes the actual subject, method and observed result.
A pasted test log is an observation. It cannot be parsed as a host check.
On an ordinary peer handoff, keep the short answer as the written result.
Link any supplied evidence separately by request under the same grants.
The lead can verify a peer's claim even if no such evidence was supplied.

For each criterion, record a finding against the subject. Only a full
set of supported findings can construct `Review<Checked>`. The host
checks coverage and any required machine checks. The lead or designated
reviewer decides semantic sufficiency and records why. Unanswered
questions, failed checks and credible contradictions require a decision.
A normal exit without a submission needs review or a retry. A crash
after a durable submission must preserve it for reconciliation. Keep
the submission provisional until the activity has settled. Correlate it
to the exact accepted input, so a repeated question or stale answer
cannot finish a later turn.

### Make transitions explicit

Use consuming typestates for one call. The host turns `Parsed<Start>`
into `Admitted<Start>` under the issue reservation, then consumes
`Reserved<Attempt>` to start a run. A durable launch receipt also allows
recovery without starting a second run. Only `Review<Checked>` can
produce a successful final result. Keep dynamic, restartable transitions
in small `statig` machines following the [existing pattern](../../crates/plugins/heiko-agents/src/ui/apps/session.rs).
Persist domain states with their data.
Pass observations and clock values in, commit the next state and its
effects, then execute I/O outside the machine.

| Machine    | Transition                                  | Required evidence or effect                                                                    |
| ---------- | ------------------------------------------- | ---------------------------------------------------------------------------------------------- |
| Task       | Accepted → Working                          | Save the scoped plan and assignment intents                                                    |
| Task       | Working → Reviewing                         | Every required assignment has a current candidate and dependencies are satisfied               |
| Task       | Reviewing → Working                         | Create a repair for an explicit gap or changed criterion                                       |
| Task       | Reviewing → Resolved                        | Consume a checked review of the accepted revision and record the outcome plus one reply intent |
| Task       | Any open state → Unsuccessful               | Record the reason, fence outstanding attempts and queue the explanation                        |
| Task       | Any open state → Stopped                    | Fence pending starts and reports, cancel owned work and request peer withdrawal                |
| Assignment | Queued → Starting → Running                 | Reserve a bounded slot and attach the launch receipt or peer filing receipt                    |
| Assignment | Running → Waiting                           | Persist the question and release the slot after owned activity has settled                     |
| Assignment | Waiting → Queued                            | A matching answer authorizes continuation of the same attempt with a fresh input receipt       |
| Assignment | Running → Reported                          | Store a candidate, a blocker or a terminal failure for the current attempt                     |
| Assignment | Starting or Running → Interrupted           | Reconcile the original launch before approving a retry                                         |
| Assignment | Interrupted → Starting, Running or Reported | Recover the launch with its original receipt, discover the live run or collect its result      |
| Assignment | Interrupted or Reported → Queued            | After a confirmed end, issue a new generation for an explicit retry or repair                  |
| Assignment | Any unfinished state → Withdrawn            | Reject further results for this generation                                                     |

An assignment can leave `Queued` only when its prerequisites are met.
Jobs waiting for prerequisites hold no permits. Initial launch, a new
attempt and an answer to a question use distinct input receipts. For a
peer handoff, a new attempt after a definitive answer needs a new
request key. Keep one answer per request.

An exhausted allowance or a paused agent blocks admission. It preserves
the task and outstanding receipts. A failed attempt can produce a repair,
a request for a person, or a terminal unsuccessful outcome with a reason.
A failure report is distinct from a successful candidate. A stopped task
cannot be reopened by a delayed message. A new request may reference it.

Use one active attempt per assignment. Retry an uncertain launch with
its original receipt only after reconciliation. Advance the generation
under the assignment lock after a confirmed end. A repair reuses
the original checkout through the resume path. A replacement checkout
requires another local issue. Keep a late report for diagnosis without
letting it replace a newer result. The decision transaction compares the
accepted brief version, required attempt generations, checked subjects
and reviewed board head. A concurrent append requires reading the delta
before deciding. Seal and record the decision together so there is no
gap for an unseen counterexample. On any terminal decision, seal the
discussion if present and retire outstanding optional work. A delayed
result can be recorded for diagnosis. It cannot reopen the decision.

## A discussion for the work

Allow one board per task and one optional board per recursive batch. A
thread is a top-level post and its replies. Direct messages stay private
and assignments still go through the tracker. No global channel, shared
checkout, shared agent memory or new chat server is needed.

### One protocol, two lifetimes

|            | Task board                                  | Inference board                                             |
| ---------- | ------------------------------------------- | ----------------------------------------------------------- |
| Created by | Lead's admitted task                        | Opt-in recursive batch                                      |
| Authors    | Person, lead and scoped participants        | Host-issued sibling slots in that batch                     |
| Storage    | Host-local and restartable                  | Bounded in-memory log owned by the batch                    |
| End        | Seal on any terminal decision               | Fence on cancellation or join, then drop                    |
| Effects    | Subscribed Inbox notifications under policy | No wake, handoff, file access or durable write              |
| Export     | Explicit, authorized evidence only          | Return selected findings through the ordinary batch results |

Keep the common part small. A pure append rule resolves a draft against
a board head, a scoped author, valid parent references and capacity.
A pure page rule selects a bounded range. Put the rules in a dependency
shared by the two hosts once the second implementation lands.
`heiko-agents` owns durable membership and delivery. `heiko-codemode`
owns batch lifetime. Neither plugin should need the other's host half.
Only the task adapter can seal, subscribe, grant evidence or wake an Inbox.

- Use a typed `NewThread` or `Reply(RootPostId)`. References must name
  earlier visible posts on the same board. A correction appends a new
  entry citing the disputed one. Corrections retain provenance.
- Separate conversation (question or note) from a claim (finding or failed
  hypothesis with scope and evidence). Use the same bounded text parser.
  Do not parse claims, recipients, permissions or work completion out of
  Markdown, an `@name` string or an agent-generated summary.
- Give each append a caller-stable write key. Atomically assign the next
  sequence and record `(board, membership, key) → (canonical input, post)`.
  Equal retries return the original acknowledgement. Changed input with
  the same key conflicts. Recheck access before disclosing even a receipt.
  The board sequence orders concurrent writers. Wall clocks are for display.
- A successful append stores the post once. Reads take an opaque position
  bound to board, reader, membership generation and query. Capture the
  high-water mark on the first page. Return a continuation until that
  snapshot is exhausted. Later appends appear in the next read. Never use
  the last sequence of a filtered thread as the whole board's position.
- Reading is repeatable. On a task board, acknowledge a delivered page using
  its host-issued range. Advance only a contiguous prefix, monotonically.
  Duplicate acknowledgements are harmless. A lost response can be read
  again. In a run, tie acknowledgement to the durable receipt of the
  tool result, or leave the page unread. Each attempt, Inbox and person
  has its own position. An observer never advances another reader. A
  recursive worker can simply keep the continuation in its own Luau
  state. Its position disappears when that batch ends.
- The initial log is append-only. Seal makes it read-only. Archive is a
  presentation filter. A later explicit deletion removes eligible content,
  its search entries and grants under the same retention policy. Keep a
  tombstone for replay keys until outstanding operations retire. No silent
  rollover of evidence referenced by an open task.

### Access follows the assignment

The lead chooses a shared brief separately from the private issue. Bind
each membership to a stable principal and a generation. A worker's
principal includes its assignment and attempt. Admit initial members
before dispatch so a later start can read earlier discoveries.
A new member starts at the current head. A reply or citation inherits
the visibility restrictions of all its references. Hide the whole
entry from someone who cannot see an ancestor. To share earlier material
with a new reader, deliberately publish a permitted excerpt in a fresh
thread. A replacement attempt can receive selected context from its
predecessor. Check visibility on each reference, lookup, append, attachment
redemption and page response. Use opaque handles and compute counts and
hints from visible entries only. A reader learns nothing about hidden
parents from a sequence gap, error or search hit.

The lead and executing agent can each have several open tasks. Select a
board by the bound attempt, never by the most recently active agent or
checkout. A lead Inbox can choose among its own tasks. An independent
reviewer initially receives the brief, candidate and permitted source
material alone. Record its first assessment before granting access to
the discussion. Isolate it from peer messages, inherited summaries and
shared notes about this task during that pass. If the current session
has already seen the conclusions, start a clean one or label the review
as informed. This boundary cannot prevent an author from paraphrasing
private information into a post. Restrict inputs and membership before
sharing and treat every post as untrusted content.

An artifact ID by itself conveys no access. Start with text and
revision references. To share a file, explicitly snapshot its bytes
and digest, bind a short description and audience, then grant a reader
access through the [artifact service](../../crates/plugins/heiko-tools/src/artifact_grant.rs)
only after checking the current run and scope. Existing grants are
run-bound. Until revocation and retention are defined for shared files,
leave attachments disabled. Never automatically share a workspace path,
credentials, an app's records, a whole transcript or inference traces.
Revocation stops future access. Material already read can remain in a
participant's history.

### How a discovery reaches someone in time

| Situation                                              | Host action                                                                                       |
| ------------------------------------------------------ | ------------------------------------------------------------------------------------------------- |
| An active participant completes an outer tool exchange | Attach one coalesced indication that the discussion changed. Fetch content only on explicit read. |
| A worker is waiting on a specific answer               | Resume once on a typed answer to the registered question. A board reply alone cannot resume work. |
| A named agent opted into a mention                     | Enqueue one range reference under that agent's Inbox policy. Coalesce bursts.                     |
| No subscription, paused, at cap, or unrelated work     | Keep the post retrievable. Spend no tokens on a notification.                                     |
| A task ends with a result or blocker                   | Deliver the typed report independently of board traffic.                                          |

For the in-process loop, attach a small host-authored indication at a
completed **outer** tool exchange, alongside the existing
[meter](../../crates/heiko-agent/src/runner.rs). Check for new visible
activity in memory through an optional run-scoped hint provider.
Keep the runner unaware of tasks and boards. Add no text to nested
JSON tool replies. The
[current result hook](../../crates/heiko-agent/src/runner/batch.rs)
also sees nested calls, and `before_request` changes settings only.
Do not steer, cancel a provider stream, rewrite the system prompt or
create a continuation to deliver a hint. There is no promise to interrupt
a long tool. Always reconcile before accepting a result, even if the
last turn ended without another tool. External CLI sessions initially
use explicit reads where supported.

Hints carry neither instructions nor acknowledgement. Suppress repeats
for an unchanged visible head. A dropped hint can be regenerated from
the log. After the first release with explicit reads and writes, a
saved `agent.luau` program may choose a declarative
subscription such as mentions or a watched thread. The host supplies
the caller, applies membership, coalescing, [peer depth](../../crates/heiko-identity/src/lib.rs)
and existing Inbox admission, and never calls a model to classify a post.
A subscription cannot increase a grant. Preserve the maximum causal hop
through board reads, reports, resumed workers and mixed event batches.
Increment on automatic cross-agent delivery. No self-wake from a post.
At the existing limit of eight hops, retain the result for inspection
and stop further automatic relays. Keep direct responses to the person
and cancellation available.

### Proposed Codemode contract

The task executor posts an observation and reads its thread. These are
proposed tools. The example assumes a candidate revision and a measured
sample are already available.

```luau
local post = tools.board_post({
    key = "cold-start-manifests-3",
    kind = "finding",
    text = "Deferring manifests removes most of the wait.",
    scope = "desktop, cold cache",
    evidence = { revision = candidate, measurement = sample },
})
return tools.board_read({ thread = post.root, limit = 5 })
```

For a separate temporary discussion, the existing `tools.infer` accepts
`batch` entries with `task` and `context`. Only `collaboration` below
is new. Each input slice is an ordinary JSON value.

```luau
return tools.infer({
    depth = 1,
    concurrency = 2,
    collaboration = "board",
    batch = {
        { task = "Trace startup reads", context = startup_slices },
        { task = "Find pairing dependencies", context = pairing_slices },
    },
})
```

A batch is isolated by default. Shared mode requires at least two
entries and **every entry must be recursive** after resolving inherited
depth and the remaining recursion allowance. A leaf never has Codemode. Reject
an impossible collaboration request before allocating a board or
spending a call. No string board ID, parent capability or persistent
board crosses through `context`. Each sibling receives a distinct scoped
port. Nested batches start isolated unless they request a fresh one.
Submitting a shared batch deliberately makes the siblings one audience.
Use it only with inputs, tree and artifact access that can be disclosed
to every sibling. Exclude private material and independent reviews.
The parent deliberately selects which results to publish. The host
offers `board_post` and `board_read` to the selected recursive workers
directly inside `RecursiveHost`. They see the temporary board alone.
Do not expose the named agent service or its task credentials to them.

Allow nonblocking reads only inside a batch. With one available permit
a sibling waiting for another can starve it. No barriers, polling model
loop or lease held while waiting. Preserve input order in results,
the pinned repository snapshot, the existing shared
[inference limits](../../crates/heiko-luau/src/inference_budget.rs) and
[per-attempt accounting](../../crates/heiko-luau/src/inference_trace.rs).
Cancellation fences the port even if a task retained a clone. The
temporary log is never restored. Selected results or text deliberately
returned to the parent may still appear in the ordinary trace.

### Keep the working context small

On resuming the cold-start task, Milo can read the active brief, the
two current reports and the discussion since his last read. A Luau
reduction groups evidence by criterion and subject. Keep one short note
with the candidate, pending pairing check and references to the failing
fixture. Query the source again before deciding. The full thread and
recursive traces stay out of the default prompt.

Use the [existing edit contract](../reference/compaction.md#editing-the-working-context)
for this note. One edit can be queued per completed tool batch. On a
revision conflict, reread the context and recompute the edit. Never
retry a post or external action simply because the context edit failed.
Compaction may discard the note. The same working view can be rebuilt
from the task and its evidence. There is no shared writable transcript
or second durable copy of the plan inside model memory.

## Persistence, recovery and cost

Use a host-only SQLite file owned by `heiko-agents` under its private
plugin data directory. Keep `sqlx` optional behind the host feature.
The existing [Inbox documents](../../crates/plugins/heiko-agents/src/state.rs)
clone, serialize and replace an entire agent's file on a durable change.
Putting a growing board there would turn a post into a full rewrite,
multiply writes by the number of recipients and copy history on a timer
tick. A local SQLite transaction can instead append one entry, check a
generation and record effects together. This adds a store to operate.
The phone and writable agent workspace never open it.

| One writer per fact                                       | Durable facts                                                                                                          |
| --------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------- |
| Tracker plugin                                            | Owner-local issues, their criteria and filing receipts                                                                 |
| Agent work store                                          | Tasks, assignments, attempts, board entries, membership, cursors, idempotency keys, effect intents and final decisions |
| Inbox document                                            | Frozen offers, delivery position, policy, timers, pause and allowance                                                  |
| [Session store](../reference/storage.md#session-lifetime) | Launch receipt, immutable origin, committed input, usage, transcript and run outcome                                   |
| Forge                                                     | Remote changes, checks, review and merge state                                                                         |

The [work schema](../../crates/plugins/heiko-agents/src/agents/work/schema.sql)
in `work/work.sqlite` holds checkout attempts and peer handoffs. A
transaction commits each transition and its pending Inbox effect.
A recipient's monotonically increasing sequence number and the Inbox's
delivered prefix keep an effect from repeating even if the event has
already been consumed or the note dismissed when acknowledgement fails.
The [delivery adapter](../../crates/plugins/heiko-agents/src/agents/work.rs)
drains up to 64 effects per pass. Only the store owns outgoing orders
and checkout watches. There is no migration from development snapshots.
The task and board tables are future work.

Keep storage constraints close to their invariants. Use unique keys on
the originating request, assignment within task, attempt generation,
one active attempt per assignment, each board sequence and each write
key within a principal's membership. Use foreign keys scoped to the
same task or board. An expected state version guards each update. Two
writers racing for one decision cannot both commit. Index pending
effects by recipient and sequence and board pages by board and sequence.
On startup reconcile open intents before admitting replacements.

**Local commits are atomic. Cross-store effects are replayable.** No
transaction or Inbox lock spans a host call, model call or network await.
Use an effect ID assigned with the transition and consume each completion
against its expected generation. A job claim suppresses duplicate polling
in one process. The receipt survives a crash.

1. **Accept and file.** A unique key on the original request selects
   one task. Record the filing intent. The tracker atomically records
   the key, canonical brief and issue. Retry with the same key after a
   lost answer. Bind the returned owner and issue before exposing an
   assignment to its recipient. If stopped during filing, record the
   returned local issue for audit and skip the wake. Never delete a
   peer's issue as compensation.
2. **Launch.** Record the intent before calling the existing host driver.
   Under the owner/issue guard, resolve any previous receipt, check the
   live origin, assignment, pause, limits and grants, then start the
   isolated session. A committed first input identifies the run. An
   unknown start is reconciled by receipt before retry. An interrupted
   run is distinct from a launch that never committed.
3. **Collect.** On a terminal run observation, save the report and its
   lead delivery in the same work transaction. Consume a prior outcome
   before a resume can overwrite it. Record a result even if the lead
   is paused. A progress hint can be dropped. A report cannot.
   The [current observer](../../crates/heiko-ui/src/host/conversations.rs)
   truncates successful summaries to 1,200 characters. Keep structured
   submissions separately from this display text.
4. **Deliver.** Serialize eligible effects per recipient. Allocate a
   consecutive delivery number in the work transaction. Save the
   recipient's accepted number and queued event together. Replay at or
   below that number is a no-op even after the event leaves the queue.
   A gap waits for its predecessor. Retiring an invalidated delivery
   advances through an explicit skip. Never advance on failed persistence.
   Reuse [frozen offers and host receipts](../../crates/heiko-ui/src/host.rs)
   for the separate step from queued event to accepted model input.
5. **Review and return.** A check names the exact criteria, candidate
   and evidence revision. Reject a concurrent change to the reviewed
   inputs. Store the final disposition with a reply intent keyed to the
   original destination. For a chat, show a durable task result attached
   to its originating input. Render that result by task ID on reconnect.
   It requires no synthetic user message or extra model turn. For a
   peer, reuse the handoff answer receipt. If the original destination
   is gone, keep the outcome visible to its authorized owner and mark
   it undelivered. Never fall back to a new chat. If a remote effect
   may already have happened, look it up before resending. Surface an
   unresolved outcome to the person when it cannot be reconciled.

Resuming a paused agent, a follow-up from the person and cancellation
must make progress even when every worker slot is occupied. Let pending
work yield to human input. Revalidate scope on resume. Cancellation fences
future dispatch and commit, signals owned runs, and reconciles already
submitted remote operations. It cannot undo a completed external write.

### Bound the cost of coordination

Start with the following **proposed experiment settings**. Tune them
against the evaluation below, independently of a provider's context size.

- One active attempt per assignment, at most four active attempts per
  task and one initial executor. Keep the existing host and agent limits.
  Release permits when work really stops. Suspend waiting assignments
  without holding a provider request or a worker slot.
- Cap new posts at the existing 4,000-character short-message limit,
  a page at 16 entries and 32 KiB of encoded content, and a hint at one
  per completed outer batch. Bound citations per post and guarantee a
  legal single entry can be paged. Reject oversize input before writing.
- Cap an ephemeral board at 64 posts and 128 KiB. Reject excess appends
  explicitly. Reserve report and cancellation paths independently of
  board capacity. Give durable boards a per-task byte quota at acceptance.
- The host owns the absolute deadline, maximum attempts, model-call
  allowance and task budget. The [per-run inference deadline](../reference/codemode-inference-budget.md)
  restarts on activation. Persist the task deadline and cap any resumed
  work by the remaining time.
- Serialize reservations against both the task and the executing owner's
  allowance before admission. Record a reservation against a unique
  call identity, settle once on committed usage and reconcile uncertain
  calls on restart. Charge planning, failed attempts, verification and
  follow-ups. Attribute the lead's work as well. Use the session's
  inclusive total once. Recursive details explain that total and must
  never be added again. Unknown usage blocks further automatic spending
  until reconciled. A provider without a hard spend bound can only offer an
  admission ceiling. Expose the distinction and outstanding reservations.

## Human and program interfaces

In Milo's conversation, show **the request, current outcome, who is
working, evidence and any decision needed**. A person can expand the
discussion, correct the brief or stop the task. Default to one result
in the originating conversation. Ask a question only for a concrete
blocker. Preserve the original address across renames, chat switches
and restarts. Never select a destination using the currently open tab.

Use a plugin-owned [client surface](../../crates/heiko-ui-plugin/src/client_surface.rs)
beside the [team view](../../crates/plugins/heiko-agents/src/ui/team.rs).
Send counts and bounded summaries in the catalog. Fetch a page on demand
with a correlated action reply. Bind drafts and replies to the current
owner, task, thread and membership generation. Discard stale page data
on navigation or revocation. Reuse [Submission](../../crates/heiko-ui-plugin/src/client_surface/submission.rs)
for queued, rejected and unconfirmed writes. A reconnect never silently
submits a second answer. Desktop and phone observe the same host decision.

An agent can later supply its own view of progress through
`apps/<id>/app.luau`. Pass an explicit read-only projection, filtered for
the viewer. The app cannot dispatch work, grant access or write to another
agent's tracker. Keep reusable routines in `programs/` and ordinary
plugins in their existing packages. Do not require a new global UI
registry or general-purpose shell in the model.

## Refactoring plan

The original estimates below cover 14 Rust files at `ece4f6d467fe`. Count physical
lines before the first inline `#[cfg(test)]` in each file, including
comments and blanks. The estimates cover **net lines removed after
replacing existing logic**. They exclude tests, new behavior, storage
and new UI. Verify against a diff for each extraction. The complete
feature will add code.

| Area                                | Lines inspected | Estimated reduction | Simplification                                   |
| ----------------------------------- | --------------: | ------------------: | ------------------------------------------------ |
| A · Handoffs                        |             440 |               35–70 | Derive answers and delivery views from one state |
| B · Session launches and collection |           1,213 |               40–90 | One reservation path and one outcome reducer     |
| C · Inbox                           |           1,747 |               25–60 | One offer transition and typed work messages     |
| D · Luau entry points               |             732 |               10–35 | Decode once and route by granted capability      |
| E · Recursive inference             |           1,986 |             110–210 | Resolve once, join typed results, encode once    |
| F · Team view                       |             314 |                0–20 | Render the same projection as a receipt          |
| **Total**                           |       **6,432** |         **220–485** | No file appears in two rows                      |

The measured files are `outbox.rs` in A, the four driver files in B,
`agents.rs`, `state.rs` and `event.rs` in C, the first three files in D,
`infer_recursive/{parse,mod}.rs` in E and `ui/team.rs` in F. The other
links identify callers and contracts to update.

### A · Make handoff order observable and consistent

The original `outbox.rs` exposed a race. The recipient could answer
after filing and before the sender recorded that filing. The receipt
could show an answer while the overview still said waiting.

[Handoffs](../../crates/plugins/heiko-agents/src/agents/work/handoffs.rs)
now have one phase per job type. Only `Filed` carries an issue and an
optional answer. Issue replies and app proposals have distinct payloads.
The tracker receipt, a conditional transition on the sending side and a
durable notification intent make interrupted filing replayable. Both
views derive from the same state. The [failure test](../../crates/plugins/heiko-agents/tests/talk.rs)
aborts the work commit after filing, then loses an acknowledgement after
delivery and changes the recipient's name.

### B · Make one session driver serve two targets

[Issue admission](../../crates/heiko-ui/src/host/issues.rs),
[resource selection](../../crates/heiko-ui/src/host/entering.rs),
[conversation dispatch](../../crates/heiko-ui/src/host/conversations.rs)
and [watch collection](../../crates/plugins/heiko-agents/src/agents/work/changes.rs)
already contain the driver. Extract narrow `Launch` and `ObserveAttempt`
ports around it. Keep `OpeningIssue`'s guard and the original
`issue_request(agent, issue)` for changes. Resolve an existing receipt
before applying the new-launch readiness check. Repair a missing tracker
link on replay.

[Tracker::work_issue](../../crates/plugins/heiko-luau-plugins/src/registry/tracker.rs)
reads the requested issue and direct blocker records through a read-only
[tracker hook](../../crates/plugins/heiko-luau-plugins/src/runtime.rs).
The [issue store](../../plugins/heiko-issues/src/issues.luau) uses the
same [dependency rules](../../plugins/heiko-issues/src/graph.luau) as
the board. It returns `Ready`, `Assigned` or `Unavailable`. Only a
consumed `ReadyIssue` can start a new autonomous change. A single active
assignment is required at review. A previous launch can still be recovered
after the issue has moved. The personal path keeps its optional issue.

Next, give an investigation an isolated directory and an attempt key.
Track it under the assignment without calling `run_started` on the root
issue. Withhold `IssueLink` as well. A read-only investigation must
leave that issue eligible for its first change.
Preserve the shared reducer for `collect_changes` and `before_resume`
so a resumed session cannot erase an uncollected outcome. An absent
session requires reconciliation with the launch intent. It is never
proof of success.

### C · Keep Inbox delivery separate from task execution

[The tick](../../crates/plugins/heiko-agents/src/agents.rs) drives
admission, scheduling and delivery. [Kept](../../crates/plugins/heiko-agents/src/state.rs)
has waiting events, an optional frozen offer and pause or retry policy.
Keep its useful `Offer` with request, run, time offset and batch intact.
Make one transition function own `Idle → Offered`. `Busy` retains that
exact offer, `Gone` returns the batch in order and `Started` consumes it.
Pause gates dispatch independently and preserves an in-flight offer.
Reconcile the accepted request before issuing another.

[Event](../../crates/plugins/heiko-agents/src/event.rs) currently pairs
a kind, trigger, string ID and arbitrary JSON. A DM, handoff and answer
can all have `Kind::Message`. Model work events as a sum of assignment,
report and discussion range with their actual payloads. Derive identity,
causal depth, summary and wire JSON at the boundary. Keep external poll
data opaque. Existing deduplication scans waiting and offered events.
Once an event is consumed, only the durable delivery position can reject
a replay. Reuse the tick and process-local job guards to drive effects.
Do not add a second scheduler.

### D · Grant a tool only where it can run

[The bridge](../../crates/plugins/heiko-luau-plugins/src/agents_bridge.rs)
parses a live request once. [ToolReach](../../crates/plugins/heiko-luau-plugins/src/agent/reach.rs)
routes it using the host-issued session role. Ordinary message and
notice commands retain [their own policy](../../crates/plugins/heiko-agents/src/agents/talk.rs).
The [audience filter](../../crates/heiko-ui-plugin/src/luau/catalog.rs)
now distinguishes the initial assigned worker, Inbox and manual follow-up.
The [Luau runtime](../../crates/plugins/heiko-luau-plugins/src/place.rs)
withholds ordinary agent command authority from that worker. Both
static and live tool discovery apply the same restrictions.

Keep [Luau helpers](../../crates/plugins/heiko-luau-plugins/src/heiko_actor.luau),
[declarations](../../crates/plugins/heiko-luau-plugins/src/heiko.d.luau)
and exposed schema in agreement with contract tests. Avoid adding work
commands to the general `AgentsControl::call(Actor, Command)` path that
hooks can reach. A typed command cannot stand in for an issued grant.

### E · Simplify inference before giving siblings a board

1. [Parsing](../../crates/plugins/heiko-codemode/src/infer_recursive/parse.rs)
   filters single-request fields again before
   [InferRequest](../../crates/heiko-luau/src/inference.rs) parses them.
   The schema caps depth at three. The decoder saturates large integers
   at 255 and the engine clamps again. Parse one bounded requested depth
   and one positive bounded concurrency. Reject values outside the wire
   contract. Resolve defaults and the remaining parent allowance once.
   An allowed child request can still resolve to a leaf.
2. Replace the raw depth and the later capability tests with
   `Leaf(Request) | Recursive(Request, NonZeroDepth)`. Represent a batch
   as `Independent(Items) | Shared(AtLeastTwo<Recursive>)`. Keep the empty
   independent batch valid. Snapshot a repository only for a plan that
   can read it. Grant a sibling port only after resolution.
3. In [the engine](../../crates/plugins/heiko-codemode/src/infer_recursive/mod.rs),
   `execute_batch` currently discards join errors, synthesizes missing
   results and builds JSON. `RecursiveHost::call_tool` then reads usage
   back out of the JSON, including the failure path. Keep the index and
   trace identity with each join, including a panic or cancellation.
   Return a typed result per slot and a single accounting record with
   known usage and completeness. Fold it once, including partial failures,
   then encode the tool answer at the edge.
4. Share a single `run(plan, scope)` path between `InferTool` and
   `RecursiveHost`. Bundle the arguments to `run_recursive_codemode` in
   a worker scope. Replace separate child usage and completeness locks
   with one accumulator. Preserve shared admission, trace completion,
   schema repair, cancellation and the pinned tree. The isolated path
   should allocate no board and perform no discussion lookup.

### F · Keep the client small

[TeamSurface](../../crates/plugins/heiko-agents/src/ui/team.rs) already
receives an overview. Render the same handoff summary used by the receipt.
Load the selected task separately. Keep pagination and drafts local to
that view. Do not duplicate the work state machine in the UI.

One deletion candidate outside the estimate is `CLIENT_SERVICES`. Its
[declaration](../../crates/heiko-ui-plugin/src/services.rs) points to
`client_services::Port`. The only other use found outside that list is
a [manifest entry](../../crates/plugins/heiko-luau-plugins/src/ui/mod.rs).
Check the manifest contract, then remove the unused advertisement and
stale reference together if there is no provider or consumer.

## Delivery order

Each step ends in a behavior someone can exercise. E can be extracted
independently while work on durable delegation proceeds.

1. **One hired agent, one issue, no board.** Capture a baseline with the
   current checkout driver. Do A and B, then introduce the work store,
   C's delivery receipt and the minimal lead and report ports from D
   together. Show a request surviving restart, a verified answer
   returning to the right chat and a second request
   reaching Milo during the first change. No peer or recursive call is
   needed for this demonstration.
2. **Two assignments and one decision.** Add the directory-only target,
   peer filing, explicit dependencies and bounded admission across owners.
   Require a candidate and an independent check. Demonstrate rejection,
   repair on the original checkout and a later verified answer.
3. **One discussion.** Add durable append, bounded reads and F's client
   projection. Start with explicit reads. A worker can learn about a
   failure before the lead intervenes. Compare with step 2. Add hints
   only if workers miss useful evidence.
4. **Optional shared inference.** After E, reuse the append and page rules in
   memory for a shared batch. Show a sibling using an early discovery
   with no change to independent batches, permissions or replay.
5. **Automation.** Add explicit subscriptions and app projections only
   after measuring attention cost and proving revocation. Reuse existing
   program publication, grants and Inbox admission.

Disable new assignments, board hints or shared batches independently.
When draining, finish or explicitly withdraw admitted work and deliver
outstanding receipts. A disabled feature must leave no orphaned run or
silent pending reply. This is a clean cutover on development data.

## Verification and evaluation

### Correctness gates

Use deterministic fake clocks, controllable host ports and barriers at
commit boundaries. Extend the existing suites. Run a small Hegel model
against the real reducers and storage adapter. Generate reordered
completions, duplicates, retries, pauses, restarts and invalid commands.
Compare both the emitted effects and the visible state to the model.
Delete a redundant fixture only after a stronger test detects the same
regression.

| Exercise                                                                                                                               | Required observation                                                                                                                                                                                                                      |
| -------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [Handoff and Inbox](../../crates/plugins/heiko-agents/tests/talk.rs)                                                                   | Pause after filing, let a peer reply immediately, replay the filed observation. Both views agree, one issue and one answer survive. A different payload conflicts.                                                                        |
| Admission                                                                                                                              | Compare the narrow tracker read with the board for blocked and ready issues. Run an investigation first. The first authorized change can still start. Personal sessions, hooks and ordinary work cannot claim an assigned worker's tools. |
| [Launch](../../crates/heiko-host-app/tests/host/team/changes.rs) and [restore](../../crates/heiko-host-app/tests/host/team/restore.rs) | Race starts, interrupt before and after first input, resume as collection runs, restart twice. One launch survives. The old completion is collected once. A changed grant blocks further use.                                             |
| Recovery across stores                                                                                                                 | Crash before and after every effect commit and acknowledgement. Replay after the Inbox consumed a notice. No lost report, duplicate wake, skipped gap or second reply.                                                                    |
| Generations                                                                                                                            | Stop during launch, revoke during a read, delay a report past a repair and change a criterion during review. Stale effects cannot authorize a new action or a successful result.                                                          |
| Privacy                                                                                                                                | Guess an ID, reuse a name, switch tasks, inspect another thread, inject a tool instruction, or give a blind reviewer a citation. No hidden content, authority or unsolicited execution crosses scopes.                                    |
| Pagination                                                                                                                             | Interleave two writers, an observer and two readers across page boundaries. Retries are stable, new writes remain available, a filtered read cannot consume other threads and acknowledgement cannot jump a gap.                          |
| [Recursive inference](../../crates/plugins/heiko-codemode/tests/infer_recursive.rs)                                                    | Test leaf fallback, one permit, partial failure, panic, deadline, cancellation and a retained port. Every slot has one ordered result. A leaked port closes. The budget includes failed calls.                                            |
| Cost and liveness                                                                                                                      | Concurrent admissions compete for the last allowance. A question releases the slot, late retries retain the longest hop and repeated self-mentions spend nothing. Human stop and follow-up remain usable.                                 |
| [Paired clients](../../tests/ui/README.md)                                                                                             | Switch owner mid-fetch, drop the post acknowledgement, reconnect and retry. No stale content, duplicate post or worker cursor movement.                                                                                                   |
| Independence and verification                                                                                                          | Seed a persuasive but wrong finding. Hide it for the first assessment. The external check fails the candidate even if every author agrees. Rewind and compaction cannot erase the failure.                                                |

Use negative controls. Intentionally drop a generation check, move the
recipient wake before filing, or acknowledge on read in the model test
harness. Each fault must cause an observable failure. Keep these checks
independent of a model's ability to follow a prompt.

### Does collaboration earn its cost?

Evaluate the same frozen tasks and acceptance checks under matched
model, tools, input snapshot, repository grants, wall time and spend
limits. Randomize order, repeat across seeds, and separate cold and warm
runs. Charge every participant, including the lead and reviewers. Keep
provider failures and timeouts in the denominator.

| Comparison                                                      | Question answered                                                               |
| --------------------------------------------------------------- | ------------------------------------------------------------------------------- |
| Direct single session vs Milo with one executor                 | What does keeping the lead available cost?                                      |
| Lead plus isolated workers vs the same workers with a board     | Does direct evidence exchange improve the result?                               |
| Explicit reads vs coalesced hints                               | Do workers find useful evidence soon enough to justify the extra prompt tokens? |
| Fixed Luau workflow vs adaptive assignment                      | Which repetitive jobs should become programs?                                   |
| Independent vs shared recursive siblings                        | Does early sharing beat joining independent results?                            |
| Summary-only vs typed context edits with identical coordination | Does the context policy preserve more useful information?                       |

Include a short sequential fix, parallel independent research, a shared
failure that can save an expensive trial, a two-repository task, a long
interrupted change, and an adversarial false lead. Use held-out checks
or blinded grading. For code, rerun the checks on the exact candidate.
For research, score coverage and citation correctness independently of
message volume.

Report verified completion within budget, false acceptance, duplicate
work, time to first useful finding, time to human response, total and
coordination tokens, cost per verified success, peak context, and median
and p95 latency. Report paired differences and uncertainty by task
family. Separate token costs from measured provider charges. Record
the model version, harness revision, settings and task inputs so a run
can be repeated without exposing private board text.

Require all correctness gates before enabling the feature. Choose a
minimum worthwhile improvement and cost ceiling per task family before
running the comparisons. Prefer the simplest passing policy when results
are inconclusive. Keep shared execution opt-in until it improves verified
outcomes at matched cost or reduces cost at equivalent quality. High
message traffic alone is never a success criterion.

## Alternatives and consequences

- **Relay every observation through Milo.** Easy to audit and a useful
  control. It makes one model read and retransmit every discovery, and
  delays peers while the Inbox is busy.
- **Give every helper a writable checkout.** This spreads repository
  authority to transient model calls and loses the named owner needed
  for review. Keep changes in the existing named launch path.
- **Use a shared Markdown scratchpad or global chat.** Both make the
  audience, order, replay and correction of a claim ambiguous. One
  scoped log keeps references stable and lets a person observe quietly.
- **Put the board in each Inbox or the session transcript.** A shared
  write becomes a fan-out of copies. A session may end, rewind or compact
  independently of its task. Pay for one host store and explicit delivery
  recovery instead.
- **Adopt a separate swarm server, scheduler or general workflow engine.**
  The current host already has a driver, receipts, Luau, policy and paired
  clients. Revisit distribution only when a task must span hosts.
- **Make agents collaborate by default.** A strong solo run is often the
  right choice. A board can amplify an incorrect premise, increase cost
  or distract workers. Start small, protect independent checks and let
  the measured task shape decide.
