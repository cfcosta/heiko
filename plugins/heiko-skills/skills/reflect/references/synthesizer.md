# Filtering lessons

Use the evidence from all three passes to propose edits, backlog items or rejections. Verify only the context each finding cites. Keep the review read-only until the person approves changes.

## Criteria

Apply each criterion to every finding.

- **Durability.** Still true in six months, once paths, change ids, tool versions, and code shapes have changed.
- **Specificity.** Broad enough to apply across tasks, precise enough that a future agent recognizes when to use it. Reject platitudes ("write good code") and hyper-specific facts ("the linter has 175 tokens at limit 80").
- **Existing home first.** Propose `new skill` only when no existing skill or instructions section is a real home, the pattern recurs, and the topic deserves its own skill.
- **Evidence.** Give more weight to repeated incidents. Three readings of one event still count as one observation.
- **Decision-changing.** A future agent does something different because of the edit, not just reads more text.
- **Structural.** Route to Backlog when a lint, a script, a type, a config flag, or a runtime check could enforce it cheaply. Reject rules that are already enforced. Prose is for what a mechanism cannot enforce.
- **Skill was used.** Accept a skill routing only if the session loaded that skill. If it was not loaded but should have been, the row is `tune description: <skill>`. If neither, reject it as `skill-not-used`.
- **Already covered.** Read the target before accepting any body edit. If the proposal duplicates clear, well-placed guidance, reject it as `already-covered`: the problem was execution, not the text. If the existing guidance is buried, weak, or easy to skip, accept the row but reframe it as a wording or placement change that makes the guidance fire, not as a duplicate addition.
- **Right target.** A fact about this repository goes to its skills or its instructions file. A fact that holds across repositories goes to memory. A gap in a skill that is not in the repository (a built-in or one of the person's own) is reported as proposed text, not applied.

Drop details that drift:

- "the linter at change `kxqpmz` uses a chars/4 heuristic"
- "the skill has 175 tokens at limit 80"
- "review flagged regex backtracking on May 2"
- "we renamed the `gpt-4` model id to `gpt-4o` in the token counter"

Keep durable patterns:

- "closed lists of regexes for trigger detection are brittle, so prefer schema-validated structures"
- "skill descriptions front-load the trigger, then the action"
- "the repository's scripts run under their own lockfile, not the workspace's"
- "migrations must run before seed data in the verify skill's launch"

## Output

Use the following categories to organize the review. Keep each problem and proposal to one sentence.

### Accepted

| #   | Problem                                 | Proposal                                      | Routing                     |
| --- | --------------------------------------- | --------------------------------------------- | --------------------------- |
| 1   | a failure in a skill the session loaded | the change to that skill's body               | skill name and section      |
| 2   | a skill existed but was not loaded      | a description that makes it load next time    | `tune description: <skill>` |
| 3   | a repository rule nobody wrote down     | the rule, in the instructions file's words    | `instructions: <section>`   |
| 4   | a cross-repository fact                 | the memory note's text                        | `memory`                    |
| 5   | a recurring pattern with no home        | the new skill's name and one-line description | `new skill: <kebab-name>`   |

One row per finding.

### Rejected

For each rejected finding:

- Principle: one sentence.
- Reason: durability, specificity, existing-home, evidence, decision-changing, structural, duplicate, skill-not-used, or already-covered.

### Backlog

For each item: the pattern, where the session hit it, and the mechanism that would enforce it (the lint rule, the script, the type, the check).
