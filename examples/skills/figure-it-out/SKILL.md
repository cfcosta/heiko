---
name: figure-it-out
description: "Use for a large migration, an ambitious multi-part change or work the person will review later. Define success, verify each step and keep a short decision trail."
---

# Figure it out

## Define success

Inspect the current behavior and the instructions for this workspace. Describe the deliverable in observable terms. For example, name the test suite that must pass and the old API calls that must disappear. Record the baseline, scope, constraints and biggest unknown. Use `blast-radius` when a small edit may affect distant consumers.

State assumptions and proceed with authorized work. Ask for a decision when the person must choose a tradeoff or authorize a consequential action. Explain the options, recommendation and what can proceed independently. Respect limits on cost, access and side effects.

## Plan the work

- Split the task into independently verifiable steps. Start with the riskiest unknown. Define how to check each step and how to undo your own changes without losing other edits.
- When the design matters, use `arena` to compare alternatives against written criteria. For mechanical work, use a representative example to validate the method before repeating it.
- Work locally by default. For independent analysis, Codemode's `tools.infer({batch = requests})` can evaluate several explicit briefs concurrently. Use `recursive-decomposition` for large inputs. Inference can propose a change. You still need to implement and verify it with the tools available in this session.
- Only delegate when the person authorizes a named peer to own a separate issue and your session offers `agent_handoff`. Follow `heiko-agents`. Choose the current recipient with `agent_peers`, share a minimal brief and acceptance criteria, reuse the same key on retry and inspect `agent_receipt` for the result. Keep private records and credentials out of the brief. A `queued` handoff still awaits delivery. A `filed` handoff has a local issue. Read `answer` for a reply or proposal and verify the result before using it.

## Run and record each step

1. Write down the hypothesis and the result that would refute it. Make the smallest useful change within scope.
2. Check the real artifact. If a test passes unexpectedly, verify that it exercises the changed path. For performance claims, keep the workload fixed, repeat trials and report variation.
3. Keep improvements that meet the check. Correct or undo failed experiments without disturbing unrelated work. Record what blocked an inconclusive check and continue independent steps.
4. Keep a short chronological trail in working notes. For each decision, include the reason, relevant path or revision, check and outcome. When evidence overturns a decision, record the correction.

## Finish

Run the original completion check on the integrated result. Inspect the final diff when available. Follow the person's instructions for commits, publication and external actions. Report what changed, the evidence, important assumptions and any gaps. Distinguish verified outcomes from untested expectations.
