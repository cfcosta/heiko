--!strict
local heiko = require("heiko")
local ui = heiko.ui
local tasks = heiko.services.tasks

return ui.project_page {
    id = "tasks",
    title = "Checklist",
    body = tasks.list():each(function(task: index<heiko.ServiceRows, "tasks">)
        if task.done then
            return ui.text("Completed " .. task.title)
        end
        return ui.button("Finish " .. task.title, tasks.finish(task))
    end),
}
