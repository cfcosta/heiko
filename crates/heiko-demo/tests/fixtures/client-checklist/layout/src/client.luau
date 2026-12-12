local h = require("heiko")
local ui = h.ui
local tasks = h.services.tasks
return ui.project_page {
	id = "tasks",
	title = "Alternate checklist",
	body = tasks.list():each(function(task)
		if task.done then
			return ui.badge("Done " .. task.title)
		end
		return ui.stack({
			ui.text(task.title),
			ui.button("Finish " .. task.title, tasks.finish(task)),
		})
	end),
}
