-- heiko-todo: each chat's own ephemeral checklist, shown above the
-- composer while any step is left.
local heiko = require("heiko")
local ui = heiko.ui
local steps = require("steps")

local TODOS_SEARCH = heiko.search.namespace("todos")

-- Indexes this run's checklist items into the project-level Tantivy `todos`
-- namespace and removes any trailing slots if the list shrank.
local function sync_search(run_id, list, prev_count)
	local scope = (type(run_id) == "string" and run_id ~= "") and run_id or "default"
	for i, step in ipairs(list) do
		TODOS_SEARCH.upsert(scope .. ":" .. tostring(i), {
			title = step.text,
			notes = step.notes or "",
			status = step.status,
			run_id = scope,
		})
	end
	for j = #list + 1, prev_count do
		TODOS_SEARCH.delete(scope .. ":" .. tostring(j))
	end
end

-- What a run is told of its ephemeral checklist, as it starts.
local PROMPT = [[For your own ephemeral multi-step checklist in this chat only, use todo_write to track progress above the composer (each step has text and status: pending, in_progress, or done; at most one is in_progress).]]

local function object(properties, required)
	return { type = "object", properties = properties, required = array(required or {}), additionalProperties = false }
end

-- A step's mark: its state's icon once done or while it is the one
-- worked on, else its compact tabular number.
local function check(done, label, current)
	if done then
		return ui.status("done")
	end
	if current then
		return ui.status("working")
	end
	return ui.num(label or "")
end

-- A call that set the run's steps has no line: the band over the
-- composer shows the steps.
local function folded(model)
	local calls = nil
	for _, call in ipairs(model.step_calls or {}) do
		calls = calls or {}
		calls[call] = { line = false }
	end
	return calls
end

-- How many steps the band shows at once.
local BAND_STEPS = 5

-- The step the list is on: the one in progress, else the first not
-- done, else the last.
local function focus(list)
	for at, step in ipairs(list) do
		if step.status == "in_progress" then
			return at
		end
	end
	for at, step in ipairs(list) do
		if step.status ~= "done" then
			return at
		end
	end
	return #list
end

-- The band's lines for the run's steps: at most BAND_STEPS of them, from
-- one before the step it is on, with how many more there are done above
-- and to come below.
local function step_lines(list)
	local lines = {}
	local last = math.min(#list, math.max(1, focus(list) - 1) + BAND_STEPS - 1)
	local first = math.max(1, last - BAND_STEPS + 1)
	if first > 1 then
		table.insert(lines, ui.toned("+ " .. (first - 1) .. " done", "neutral", true))
	end
	for at = first, last do
		local step = list[at]
		local done = step.status == "done"
		local current = step.status == "in_progress"
		local label = done and ui.toned(step.text, "neutral") or ui.text(step.text)
		table.insert(lines, ui.row({ check(done, tostring(at), current), label }))
	end
	if last < #list then
		table.insert(lines, ui.toned("+ " .. (#list - last) .. " more", "neutral", true))
	end
	return lines
end

-- The step in progress, for the run's header: nil when none is.
local function doing(model)
	local current = steps.current(model.steps)
	return current and current.text or nil
end

-- The band over the composer, open until the person folds it: the run's
-- steps, from when it writes them until the next message after they are
-- all done.
local function band(model)
	local list = model.steps or {}
	if #list == 0 then
		return nil
	end
	local finished = steps.done(list) == #list
	if finished and model.ended then
		return nil
	end
	local on = nil
	for at, step in ipairs(list) do
		if step.status == "in_progress" then
			on = at
		end
	end
	local lead = { ui.bars(steps.done(list), { total = #list }) }
	if finished then
		table.insert(lead, ui.num(#list .. " of " .. #list))
		table.insert(lead, ui.status("met", nil, "all done"))
	else
		table.insert(lead, ui.num((on or steps.done(list)) .. " of " .. #list))
		table.insert(lead, on and ui.text(list[on].text) or ui.toned("Steps", "neutral"))
	end
	return ui.section("todo-band", "", step_lines(list), { small = true, open = not model.ended, lead = lead })
end

local tools = {
	todo_write = {
		kind = "change",
		description = "Replace this chat's ephemeral todo checklist (current chat only). Each step has its text (do not prefix with numbers) and a status, pending, in_progress or done; at most one is in progress. Send the whole list each time.",
		parameters = object({
			steps = {
				type = "array",
				items = object({
					text = { type = "string" },
					status = { type = "string", enum = { "pending", "in_progress", "done" } },
				}, { "text", "status" }),
			},
		}, { "steps" }),
		call = function(args, model, env)
			local list, why = steps.check(args.steps)
			if list == nil then
				error(why, 0)
			end
			local prev_count = #(model.steps or {})
			model.steps = list
			model.ended = nil
			model.step_calls = model.step_calls or array({})
			table.insert(model.step_calls, env.run.call)
			sync_search(env.run and env.run.id, list, prev_count)
			return { steps = #list, done = steps.done(list) }
		end,
		-- How far the list is; its line shows only where a view leaves it
		-- one (ADR 0064).
		step = function(input)
			local counted = input.result
			return { receipt = { ui.receipt.measure(counted.done .. " of " .. counted.steps .. " done") } }
		end,
	},
	todo_search = {
		kind = "search",
		description = "Searches todo items across runs in this project using BM25 full-text search, optionally filtered by status.",
		parameters = object({
			query = { type = "string", description = "Keywords or phrase to search for." },
			status = {
				type = "string",
				enum = { "pending", "in_progress", "done" },
				description = "Optional status to filter results by.",
			},
			limit = { type = "integer", description = "Maximum number of matching todos to return (default 10)." },
		}, { "query" }),
		subject = "query",
		call = function(args, model, env)
			local query = tostring(args.query or "")
			local limit = heiko.values.opt(args.limit)
			limit = (type(limit) == "number" and limit > 0) and math.min(math.floor(limit), 50) or 10
			local opts = { limit = limit }
			local status = heiko.values.opt(args.status)
			if type(status) == "string" and status ~= "" then
				opts.filter = { status = status }
			end
			local hits = TODOS_SEARCH.query(query, opts)
			local current_run = (env.run and env.run.id and env.run.id ~= "") and env.run.id or "default"
			local out = array({})
			for _, hit in ipairs(hits) do
				local run_id, idx = string.match(hit.id, "^(.*):(%d+)$")
				local item = {
					id = hit.id,
					run_id = run_id,
					score = hit.score,
				}
				if hit.snippet ~= nil and hit.snippet ~= "" then
					item.snippet = hit.snippet
				end
				if run_id == current_run and idx ~= nil then
					local step = (model.steps or {})[tonumber(idx)]
					if step ~= nil then
						item.title = step.text
						item.status = step.status
					end
				elseif type(status) == "string" and status ~= "" then
					item.status = status
				end
				table.insert(out, item)
			end
			return { todos = out }
		end,
		step = function(input)
			local found = (input.result and input.result.todos) or {}
			if #found == 0 then
				return { receipt = { ui.receipt.measure("no todos") } }
			end
			local rows = {}
			for _, item in ipairs(found) do
				table.insert(rows, { item.id or "", item.status or "", item.title or item.snippet or "" })
			end
			return {
				receipt = { ui.receipt.count(#found, "todo") },
				body = ui.form.tree(ui.table({ "Id", "Status", "Todo" }, rows), { folds = true }),
			}
		end,
	},
}

return heiko.plugin({
	uses = { search = true },
	tools = tools,
	start = function(plan, model, env)
		-- A list all done stays over the composer until the next message.
		local list = model.steps or {}
		if #list > 0 and steps.done(list) == #list then
			model.steps = nil
		end
		model.ended = nil
		return heiko.start({ instructions = PROMPT })
	end,
	run_end = function(_, model)
		model.ended = true
	end,
	view = function(model, env)
		return { band = band(model), doing = doing(model), calls = folded(model) }
	end,
})
