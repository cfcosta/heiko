---
name: blast-radius
description: 'Use for "what could this break?", a blast-radius review or a deceptively small diff. Trace failures beyond direct callers and test the assumptions that determine safety.'
---

# Blast radius

Find a realistic way a change could break another component. Identify the one or two facts that would rule it out and look for evidence that could disprove them.

## Trace the change

1. Pin the input. Read the supplied diff or, in an attached checkout with VCS tools, use `vcs_diff` for current edits or `vcs_log` and `vcs_show` for history. Check for truncated output. Read the relevant files and the dependency version actually in use, including local patches.
2. State the behavioral change and the safety condition. For example, removing a guard early is safe only if no reader can observe the intermediate state.
3. Trace a concrete input from the changed code to its consumer. Check the boundaries that apply.
   - Locks, destructors, cleanup order and cancellation between a write and its acknowledgment.
   - Stored records, positional formats, old readers, defaults, migrations and schemas owned elsewhere.
   - Public exports, feature flags, generated code, scripts and other readers of shared files.
   - Event order, retries, duplicate delivery, timeouts and stale caches.
4. For a wide review, partition by failure mode using `arena`. Work locally. If available, batch independent read-only questions with `tools.infer` over explicit evidence. Check every claim against the source. An investigation alone is no reason to assign work to a teammate.

## Test the decisive fact

Pick the smallest input that distinguishes the safe and unsafe behavior. Use an existing focused test or an isolated reproduction against the actual implementation. When practical, show that the same check detects the bad case. Exercise restart, cancellation or a second reader if that is where the failure appears.

Respect the requested scope. Use `exec_command` only when available and authorized. Keep probes away from live data and services. For a read-only review, avoid changing tracked files. If you cannot run a check, trace the path as far as possible and mark the remaining assumption **unproven**.

## Report

Lead with confirmed risks in order of impact. Give the trigger, affected consumer, consequence, source location and reproduction for each. State the decisive safety condition and distinguish a source trace from a passing test or observed product behavior. List cleared cases and remaining gaps separately. Include the cheapest regression check and redact private data from evidence.
