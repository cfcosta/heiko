---
name: how
description: "Load when asked how X works, for a walkthrough before you change code, or where something should live (which module or package owns it, is this the right layer). Trace real behavior and explain the architecture. For motivation and history, load `why`."
---

# How

Answer "how does X work?" at the level a senior engineer needs when they join a subsystem. The reader should come away with a working mental model. The answer should not read like annotated source code.

Change no files while you do this. There is nothing to commit.

## 1. Trace the behavior

Work in this session. If the question is vague, state your reading and proceed. For a small utility or a single function, read the implementation and its callers and explain it in one pass.

For a subsystem, trace two to four angles separately. Start with a real request or action. Follow its data through entry points, storage, decisions, failure and retry paths, and configuration as relevant. At each boundary, record the input, output, owning code and the file and symbol that prove it. Look for tests that exercise the surprising cases.

Use `grep`, `find`, `ls` and `read` where available. If the checkout is missing, use the evidence the person supplied and identify what you cannot verify.

## 2. Check the difficult parts

For a large checkout, Codemode can investigate a bounded question with read-only recursive inference. For example, adapt the paths and question to the code you found.

```luau
return tools.infer({
    depth = 1,
    context = { entry = "src/router.rs", symbol = "dispatch" },
    task = "Trace retry handling from the supplied entry. Use tools.repo_read and tools.repo_list on the pinned snapshot. Cite files and lines. Flag gaps.",
})
```

Use this only when inference and a repository snapshot are available. Pass the relevant context explicitly. Check the result against the source yourself. If the call fails, continue with direct reads. Reconcile conflicting evidence and name any paths you could not trace.

## 3. Explain

Lead with an overview and introduce only the concepts needed to follow the flow. Walk through the example in order. Say which component makes each decision and where the data goes. A short diagram can clarify boundaries between components.

Give a compact map of relevant files and call out non-obvious behavior. For placement questions, name the module that should own the change, the boundary it sits behind and the closest existing example.

Use the `humanizer` skill for a final prose pass.
