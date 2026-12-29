# Check for new failures

The `checks` example expects a server named `build-ci` with a `checks` tool returning `{checks = {{id = "7", failed = true}}}`. Adapt both the program and tests to the available connection. In `programs/build-checks.luau`, the `items` function keeps only failed checks. The poll remembers the first result as a baseline, then wakes you for each new failure key. Use a key that distinguishes retries if each retry matters.

```luau
local draft = tools.workspace_read({})
local example = tools.skill_example({name = "heiko-agents", example = "checks"})
return {current = draft.files, example = example.files}
```

Merge the desired triggers and tests into the draft. Save it and pass `saved.revision` to `program_test` to check the files, grants and tests without activating triggers. This example moves an existing weekday briefing from 08:30 to 08:45 and preserves other work.

```luau
local draft = tools.workspace_read({})
local path = "programs/morning-briefing.luau"
local revised, count = draft.files[path]:gsub("08:30", "08:45", 1)
assert(count == 1, "Check the current briefing time")
draft.files[path] = revised
local saved = tools.workspace_save(draft)
local report = tools.program_test(saved.revision)
assert(table.find(report.triggers, "morning"))
return tools.program_publish(saved.revision)
```

Publishing tests again. A failure keeps the active program. Read a fresh workspace revision after each activation or revert. To undo the latest edit, call `tools.program_revert({version = tools.program_read({}).version})`. Undoing the first install removes its triggers. Explain the change and when the person can expect the next action.
