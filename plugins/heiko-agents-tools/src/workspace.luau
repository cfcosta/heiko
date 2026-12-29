-- A working copy is private to the current agent. Activating it requires
-- an explicit app_publish or program_publish, with its own tests and grants.
local author = require("author")
local command = author.commands(require("heiko").cmd.agents.workspace)
local object = author.object
local app = author.app
local revision = object({app=app, stamp=author.stamp}, {"stamp"})
local draft = object({revision=revision, files=author.files}, {"revision", "files"})

return {
    list = command("list",
        "Find your private application folders, including drafts you have not published.",
        author.empty, object({apps={type="array",items=app}}, {"apps"})),
    read = command("read",
        "Read actual workspace files for an app or your program, including unpublished edits. "
        .. "Edit draft.files, save the whole draft with workspace_save, then test and publish saved.revision.",
        object({app=app},array({})), draft),
    save = command("save",
        "Save the complete working copy without activating it. Keep draft.revision intact and edit draft.files. "
        .. "Test and publish the returned revision. On conflict, read again and merge your edits.",
        draft, draft),
}
