-- A working copy is private to the current agent. Activating it requires
-- an explicit app_publish or program_publish, with its own tests and grants.
local author = require("author")
local command = author.commands(require("heiko").cmd.agents.workspace)
local object = author.object
local app = { type = "string", description = "An app folder name. Omit for your agent program." }
local change = object({
    app = app,
    base = author.version,
    files = author.files,
}, { "files" })
local draft = object({
    stamp = { type = "string", description = "The exact workspace_read stamp." },
    change = change,
}, { "stamp", "change" })

return {
    list = command("list",
        "Find your private application folders, including drafts you have not published.",
        author.empty, object({apps={type="array",items=app}}, {"apps"})),
    read = command("read",
        "Read actual workspace files for an app or your program, including unpublished edits. "
        .. "Edit draft.change.files, then pass the entire draft to workspace_save before testing and publishing saved.change.",
        object({app=app},array({})), draft),
    save = command("save",
        "Save a complete working copy without activating it. Save further edits to an unpublished draft before publishing. "
        .. "Pass the workspace_read result with revised change.files. Use the returned change for testing and publication. On conflict, read again and merge your edits.",
        draft, draft),
}
