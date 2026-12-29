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
        .. "Edit change.files and call workspace_save with the whole result, or test and publish change.",
        object({app=app},array({})), draft),
    save = command("save",
        "Save a complete working copy for a later session without running or activating it. "
        .. "Pass the workspace_read result with revised change.files. If stale, read again and reconcile.",
        draft, draft),
}
