local h = require("heiko")
local ui = h.ui
local tasks = h.services.tasks
return ui.project_page {
	id = "tasks",
	title = "Checklist",
	body = tasks.list():each(function(task)
		if task.done then
			return ui.text("Completed " .. task.title)
		end
		return ui.button("Finish " .. task.title, tasks.finish(task))
	end),
}
