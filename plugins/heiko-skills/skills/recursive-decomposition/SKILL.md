---
name: recursive-decomposition
description: "Load when processing oversized inputs (`art:<id>` handles), dense multi-document corpora, pairwise or multi-hop aggregation, or large structured outputs. Concrete Luau `codemode` recipes for probing, chunking, batched `tools.infer`, bounded recursion (`depth`), `.heiko/lib/` helpers, and `final_artifact`."
---

# Recursive Decomposition in `codemode` (Luau Cookbook)

When an input is large (`art:<id>`), dense across many records, or requires large structured output, do not paste raw text into your transcript. Drive the work programmatically in Luau inside `codemode`.

## 1. Probe and Stream an `art:<id>` Handle in Chunks

Read bounded byte slices with `artifacts.read_range(handle, offset, limit)` instead of dumping the whole payload into context.

```luau
-- @options: {"max_output_tokens": 800}
local handle = "art:..."
local chunk_bytes = 32768
local offset = 0
local chunks = {}

while true do
    local res = artifacts.read_range(handle, offset, chunk_bytes)
    local data = res.data or ""
    if #data == 0 then break end
    table.insert(chunks, data)
    offset += #data
    if res.eof or #data < chunk_bytes then break end
end

-- Save parsed state across turns without printing it back into context.
store("chunks", chunks)
return { chunk_count = #chunks, total_bytes = offset, sample = string.sub(chunks[1] or "", 1, 300) }
```

## 2. Filter Deterministically Before Calling `tools.infer`

Narrow the search space with Luau string patterns first so sub-calls only see relevant slices. Use `[=[ ... ]=]` for patterns (never backticks).

```luau
local chunks = load("chunks") or {}
local hits = {}
for idx, text in ipairs(chunks) do
    for line in string.gmatch(text, [=[[^\r\n]+]=]) do
        if string.find(line, "ERROR", 1, true) then
            table.insert(hits, { chunk = idx, line = line })
        end
    end
end
store("hits", hits)
return { hit_count = #hits, first = hits[1] }
```

## 3. Parallel Map-Reduce with `tools.infer({ batch = ... })`

Never call `tools.infer` sequentially in a loop over small items. Build a `batch` array and run one concurrent call (leaf `depth = 0` calls default to the fast tier).

```luau
local chunks = load("chunks") or {}
local item_schema = {
    type = "object",
    properties = {
        matches = {
            type = "array",
            items = {
                type = "object",
                properties = {
                    id = { type = "string" },
                    label = { type = "string" },
                },
                required = { "id", "label" },
                additionalProperties = false,
            },
        },
    },
    required = { "matches" },
    additionalProperties = false,
}

local batch = {}
for i, chunk in ipairs(chunks) do
    table.insert(batch, {
        task = "Classify every entry in this slice. Return only matching items.",
        context = { slice = i, text = chunk },
        schema = item_schema,
    })
end

local out = tools.infer({ batch = batch, concurrency = 8 })

-- Reduce programmatically in Luau: deduplicate, count, and sort in code.
local counts = {}
local merged = {}
local errors = {}
for i, r in ipairs(out.results) do
    if r.ok and r.value and r.value.matches then
        for _, m in ipairs(r.value.matches) do
            counts[m.label] = (counts[m.label] or 0) + 1
            table.insert(merged, m)
        end
    else
        table.insert(errors, { slice = i, err = r.error })
    end
end

store("merged", merged)
return { total = #merged, counts = counts, failed_slices = #errors }
```

## 4. Recursive Sub-RLM (`depth = 1..3`) for Complex Sub-Problems

Use `depth = 1` (up to `3`) when a sub-problem itself needs iterative probing, its own `batch` fan-out, or pairwise reasoning.

- Large `context` values (>2 KiB) are NOT inlined into the child's Turn-1 prompt — the child gets compact metadata and reads the full value via `load("context")`.
- Pass `art:<id>` handles in `context` so the child can read slices via `artifacts.read_range(...)` and return its own `final_artifact(...)`.

```luau
local res = tools.infer({
    task = "Find all pairs of records in the artifact that share a conflicting timestamp. Use batch infer on candidate buckets and verify exact lines.",
    context = { source_handle = "art:...", max_pairs = 50 },
    depth = 1,
})
return { ok = res.ok, value = res.value, error = res.error }
```

## 5. Emit Large Outputs Symbolically (`final_artifact`)

Never regenerate large reports, tables, or transformed datasets token-by-token in prose. Assemble the bytes in Luau, write them to `heiko-artifacts`, and designate the handle with `final_artifact(handle)`.

```luau
local merged = load("merged") or {}
local lines = { "id,label" }
for _, m in ipairs(merged) do
    table.insert(lines, string.format("%s,%s", m.id, m.label))
end

local art = artifacts.write(table.concat(lines, "\n") .. "\n", "classified_report")
final_artifact(art.handle)
return { rows = #merged, size_bytes = art.size_bytes, lines = art.lines }
```

## 6. Reuse Helpers via `.heiko/lib/<name>.luau`

When a multi-turn task repeats the same parser, chunker, or scorer, write it once to `.heiko/lib/chunker.luau` (with `write`) and import it cleanly across scripts:

```luau
local chunker = require("chunker")
local slices = chunker.by_lines(load("raw_text"), 200)
return { slice_count = #slices }
```

## Common Pitfalls

- **Sequential tiny `tools.infer` loops:** triggers the batching guardrail and wastes latency. Always build `batch = { ... }`.
- **Printing raw blobs:** returning huge tables pollutes your transcript or triggers spill truncation. Save to `store(...)` or `artifacts.write(...)` and return only counts, handles, and small verification samples.
- **Luau syntax reminders:** use `=` in tables (`{ key = val }`), `~=` for inequality, `..` for string concatenation, 1-based array indexing, `array({})` for empty JSON arrays, and `[=[ ... ]=]` for raw strings/patterns.
