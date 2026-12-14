---
name: recursive-decomposition
description: "Load when processing oversized inputs (`art:<id>` handles), dense multi-document corpora, pairwise or multi-hop aggregation, or large structured outputs. Teaches Recursive Language Model (RLM) decomposition inside `codemode` using programmatic probing, batched `tools.infer`, bounded recursion (`depth`), and `final_artifact`."
---

# Recursive Decomposition (`codemode` + `tools.infer`)

When an input is too large to read linearly or requires dense semantic work across many items, treat the input as data in code rather than pasting it into your context window.

## 1. Probe Before Reading

Never copy a large `art:<id>` payload or long document into your live transcript.

- Inspect shape, byte size, line count, and small head/tail slices first via `artifacts.read_range(handle, offset, limit)`.
- Use deterministic filtering (patterns, headings, line offsets, JSON keys) in `codemode` to narrow the search space before spending inference calls.

## 2. Chunk and Map Concurrently with `batch`

For linear or pairwise semantic tasks (classifying many rows, extracting facts from dozens of documents, scoring candidates):

- Split the work into bounded chunks in `codemode`.
- Issue **one** concurrent call instead of a sequential loop of small calls:
  ```
  local batch = {}
  for i, chunk in ipairs(chunks) do
      table.insert(batch, {
          task = "Extract matching entries as JSON.",
          context = chunk,
          schema = item_schema,
      })
  end
  local out = tools.infer({ batch = batch })
  ```
- Leaf calls (`depth = 0`) default to the fast tier and run concurrently under the shared budget.

## 3. Reduce Programmatically in Code

Aggregate, deduplicate, sort, count, and verify results in `codemode` rather than asking the model to count or merge large lists in prose.

- Keep intermediate tables in `store(key, value)` / `load(key)` across turns when working iteratively.
- Only print compact summaries or verification counts back to your transcript.

## 4. Nest Recursion (`depth = 1..3`) Only for Sub-Problems That Need Code

Use `depth = 1` (up to `3`) when a sub-problem itself requires iterative probing, code-driven decomposition, or its own `batch` fan-out.

- Large `context` values passed to `depth > 0` are preloaded in the child's `load("context")` with only compact metadata in its opening turn.
- Pass `art:<id>` handles when a child needs range access via `artifacts.read_range(...)`.

## 5. Emit Large Outputs Symbolically (`final_artifact`)

Do not regenerate massive outputs token-by-token in your final reply.

- Assemble the full output programmatically in `codemode`, write it with `local art = artifacts.write(content, "result")`, and designate it with `final_artifact(art.handle)`.
- Report the handle and a concise verification summary in your response.
