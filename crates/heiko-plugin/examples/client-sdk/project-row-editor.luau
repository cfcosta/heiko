--!strict
local h = require("heiko")
local edit = require("stateful-edit")
local query = h.services.tasks.list()

return h.ui.project_page {
    id = "tasks",
    title = "Checklist",
    body = query:each(function(row)
        return h.ui.text(row.title)
    end),
    editors = {
        h.ui.row_editor {
            id = "finish",
            component = edit,
            input_fields = { title = "title", note = "note" },
            edit = { key = "task", source = query },
        },
    },
}
