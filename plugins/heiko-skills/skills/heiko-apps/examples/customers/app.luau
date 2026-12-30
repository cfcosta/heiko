local customers = require("customers")
local board = require("pipeline")
local followups = require("follow-ups")
local app = { export = customers.export }

function app.init()
	return { records = array({}), nextId = 1, query = "", offsets = {} }
end

function app.view(data, ctx)
	local matches, pipeline, due, total = customers.query(data, ctx.today)
	local function page(title, draw, ...)
		local editing = data.editor
		if editing and editing.page == title then
			return {
				title = title,
				record = editing.id and "customer-" .. tostring(editing.id),
				body = customers.editor(data),
			}
		end
		return { title = title, body = draw(data, ...) }
	end
	return {
		title = "Customers",
		daily = true,
		pages = {
			page("Customers", customers.list, matches, ctx.today, total, pipeline, due),
			page("Pipeline", board, pipeline, total),
			page("Follow-ups", followups, due, ctx.today),
		},
	}
end

function app.update(data, action, args, fields)
	if action == "new" then
		data.editor = { page = "Customers" }
	elseif action == "edit" then
		data.editor = args
	elseif action == "cancel" then
		data.editor = nil
	elseif action == "save" then
		customers.save(data, fields)
		data.editor = nil
	elseif action == "confirm" then
		data.editor.removing = true
	elseif action == "remove" then
		local _, index = customers.find(data, data.editor.id)
		table.remove(data.records, index)
		data.editor = nil
	elseif action == "stage" or action == "find" or action == "clear" then
		if action == "stage" then data.stage = args.stage end
		data.query = if action == "clear" then "" else fields.query
		data.offsets.Customers = 0
	elseif action == "page" then
		data.offsets[args.key] = args.offset
	elseif action == "move" then
		customers.find(data, args.id).stage = args.stage
	elseif action == "done" then
		customers.find(data, args.id).date = ""
	else
		error("Unknown customer action")
	end
	return data
end

return app
