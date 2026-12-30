-- A page with actions: a run's to-do list, which the person keeps from
-- the plugin's page and the sidebar opens.
local heiko = require("heiko")
local ui = heiko.ui

return heiko.plugin {
	nav = { label = "To-do", icon = "check" },
	actions = {
		-- An action is `(args, model, env)`, and changes the model in place.
		add = function(args, model)
			if args.text and args.text ~= "" then
				model.items = model.items or {}
				table.insert(model.items, { text = args.text, done = false })
			end
		end,
		done = function(args, model)
			local item = (model.items or {})[args.at]
			if item then
				item.done = true
			end
		end,
	},
	view = function(model)
		local items = model.items or {}
		local open_rows = {}
		local done_rows = {}
		for at, item in ipairs(items) do
			if item.done then
				table.insert(done_rows, ui.toned(item.text, "neutral"))
			else
				table.insert(
					open_rows,
					ui.row({ ui.text(item.text), ui.spacer(), ui.button("Done", "done", { at = at }) })
				)
			end
		end

		local total = #items
		local left = #open_rows
		local completed = #done_rows
		local sections = {}

		if total == 0 then
			table.insert(sections, ui.empty("No to-dos yet. Add one below."))
		else
			local percent = math.floor((completed / total) * 100)
			table.insert(
				sections,
				ui.row({
					ui.metric("Open", left, { tone = if left > 0 then "info" else "good" }),
					ui.metric("Done", completed, { tone = "good" }),
				})
			)
			table.insert(
				sections,
				ui.progress(percent, {
					label = string.format("%d of %d done", completed, total),
					tone = if left == 0 then "good" else "info",
				})
			)
			if left == 0 then
				table.insert(sections, ui.alert("good", "Everything on the list is done."))
			else
				for _, row in ipairs(open_rows) do
					table.insert(sections, row)
				end
			end
			if completed > 0 then
				table.insert(sections, ui.disclosure("Completed (" .. tostring(completed) .. ")", done_rows))
			end
		end

		table.insert(sections, ui.rule())
		table.insert(sections, ui.input("new", { placeholder = "Add a to-do", submit = "add" }))

		return {
			page = ui.stack(sections),
			row = left > 0 and { line = tostring(left) .. " to do" } or nil,
		}
	end,
}
