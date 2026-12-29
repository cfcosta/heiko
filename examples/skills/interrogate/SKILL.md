---
name: interrogate
description: 'Load for "interrogate", "adversarial review", "challenge this", "stress test this", "find blind spots" or "tear this apart". Makes you review changes through separate lenses (correctness, structure, verification and security) and sort findings into Act on, Consider, Noted, Dismissed.'
---

# Interrogate

Review a set of changes adversarially, through two or three lenses, then judge the findings as a pragmatic lead. The deliverable is a sorted verdict. Do not apply any change yourself, and do not let a reviewer apply one.

## Step 1: Scope

Use the commits, files or sketch the person names. Otherwise inspect the working copy with `vcs_diff` and identify relevant commits with `vcs_log` and `vcs_show` where available. Record the change IDs oldest first, the affected files and any uncommitted work in scope. Leave the checkout unchanged.

## Step 2: Intent

Summarize the intended outcome and any settled constraints in one paragraph. Ask for clarification only if different readings would materially change the review.

## Step 3: Review through the lenses

Read `references/reviewer-prompt.md`, `references/rubric.md` and `references/code-quality-review.md`. Fill the template for each lens with the same intent and scope.

- **A. Correctness and root cause.** The rubric's Correctness and Root Causes vs. Symptoms sections. Trace execution paths. Ask whether the change fixes the real problem or a symptom.
- **B. Structure, the "code judo" lens.** The code quality lens and the rubric's Structural Integrity and Complexity Budget sections. Look for the restructuring that makes branches, helpers or layers disappear.
- **C. Verification and security.** The rubric's Verification and Security sections. Ask how anyone can tell this works, and trace every untrusted input to its sink.

Use all three for anything beyond a small change. For a small, local fix, A and C are enough.

Review each lens separately. For a broad change, use Codemode's `tools.infer({batch = reviews})` when available. Each item has a `task` with its filled brief and `context` with the diff or sketch and supporting source. Include uncommitted changes explicitly. Set `depth = 1` for read-only repository exploration when a tree is available. Check each result and cover any failed lens yourself.

## Step 4: Synthesize

Merge duplicate findings and record disagreements. Check each proposed blocker against the current source or sketch yourself. Trace the call chain and run a focused check in the current checkout when feasible. Identify anything you could not verify.

## Step 5: Lead judgment

You are the lead reviewer, a pragmatic senior engineer, not a neutral aggregator. Read `references/lead-judgment.md`. Put every finding in one bucket, with the lenses that raised it and a one-line reason.

- **Act on.** Real issues that affect correctness, security or maintainability given the actual goals. They would block a real review.
- **Consider.** Legitimate, but you are not sure they outweigh the cost of fixing them now. Worth the person's attention.
- **Noted.** Technically valid but not actionable: context-dependent, premature optimization, or low impact at this stage.
- **Dismissed.** Wrong, nitpicky, or missing context, with a brief reason.

## Output format

### Intent

> The intent paragraph from step 2.

### Scope

The changes or sketch reviewed and the files in scope.

### Reviewers

List each lens, how you reviewed it and the finding count.

### Act on

Each: the description, the lenses that raised it, why it matters, and what you checked yourself.

### Consider

Each: the description, the lenses that raised it, and the tradeoff.

### Noted

A brief list.

### Dismissed

Each with a brief reason.

### Agreement map

Where the lenses agreed and where they diverged, and what that pattern says about the change. Name any area no lens covered.

After the verdict, stop. Fixing the Act on items is a separate task the person starts, or the next step of the playbook that called this skill.
