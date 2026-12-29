---
name: arena
description: 'Use for "arena this", competing designs or independent slices of a larger task. Set criteria first, compare the evidence and verify one combined result.'
---

# Arena

Use a **race** to compare solutions to the same problem. Use a **partition** to cover independent parts of a problem, such as storage, cancellation and recovery. Keep the work in this session by default.

## Frame the comparison

1. Name the artifact, constraints and observable completion check. For measurements, pin the revision, workload, sample count and run order.
2. Pick three to six criteria you can actually check. Mark any that rule out a candidate on their own.
3. Write each brief before drafting solutions. Give each the goal, evidence, scope and check. For a race, vary the approach, such as minimizing the API versus moving an invariant into the data model. For a partition, name the boundary each slice covers.
4. Set the rule up front. Take the first verified pass if speed matters, rank all candidates if comparison matters, or pick a base and incorporate specific improvements. A partition needs a result for every slice.

## Produce candidates

Draft proposals locally under neutral labels. Keep alternatives as sketches, sample calls or proposed edits until you choose what to implement. For a read-only request, stop at recommendations.

When Codemode offers `tools.infer`, you can compare independent briefs concurrently. In this example, `evidence` holds the task, constraints and relevant code.

```luau
return tools.infer({batch = {
    {task = "Sketch the smallest API. Show two calls and a failure case.", context = evidence},
    {task = "Encode the invariant in the types. Show two calls and a failure case.", context = evidence},
}})
```

Check each entry in `results` for `ok`, `value` and `error`. A failed call leaves a gap. Leaf calls see only the supplied material. Use `depth = 1` on an individual request for iterative analysis. When a repository snapshot is available, recursive calls can use `tools.repo_list` and `tools.repo_read` on that shared, read-only snapshot. They cannot edit files or run tests. See `recursive-decomposition` for larger inputs.

Keep ordinary comparisons local. Only use a named peer when the person authorized a separate tracked assignment and you have `agent_handoff`. Follow `heiko-agents` for the issue and receipt. Review the returned evidence yourself.

## Judge and verify

- Record **PASS** with the check and observed result, **ISSUES** with reproducible failures, or **BLOCKED** with the missing evidence. A proposed test still needs to run.
- Score each race candidate against the original criteria. For an independent critique, give an inference call the rubric and anonymized candidates without your ranking. Resolve disagreement by checking the artifact. Break ties on maintainability.
- For a partition, check each slice and the interfaces between slices. For a race, explain the choice of base and which ideas from other candidates improve it. Implement the combined result once, within the authorized scope.
- Run the completion check against the combined artifact. Report the selection rule, evidence, tradeoffs and any gaps. For a partition, give one row per slice and one conclusion for the whole.
