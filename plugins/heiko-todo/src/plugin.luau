-- heiko-todo: each chat's own ephemeral checklist, shown above the
-- composer while any step is left and folded into one line once done.
local heiko = require("heiko")
local ui = heiko.ui
local steps = require("steps")

-- What a run is told of its ephemeral checklist, as it starts.
local PROMPT = [[For your own ephemeral multi-step checklist in this chat only, use todo_write to track progress above the composer (each step has text and status: pending, in_progress, or done; at most one is in_progress).]]

local function object(properties, required)
	return { type = "object", properties = properties, required = array(required or {}), additionalProperties = false }
end

-- A step as a square: ticked once done, else `label`, outlined while
-- it is the one worked on.
local function check(done, label, current)
	if done then
		return ui.square("✓", "filled", "good")
	end
	return ui.square(label or "", current and "outlined" or "quiet", "info")
end

-- The line a list of steps leaves in the chat once all are done: how
-- many, a square for each, and the steps behind it.
local function finished_line(call, list)
	local inks, lines = {}, {}
	for _, step in ipairs(list) do
		table.insert(inks, "good")
		table.insert(lines, ui.row({ ui.square("✓", "filled", "good"), ui.toned(step.text, "neutral") }))
	end
	local count = heiko.count.plural(#list, "step")
	return ui.section("steps-" .. call, "", lines, { small = true, lead = { ui.toned(count, "good", true), ui.pips(inks) } })
end

-- A call that set the run's steps draws nothing: they are over the
-- composer while any is left, and the call that finished a list is the
-- line it leaves.
local function folded(model)
	local calls = nil
	for _, call in ipairs(model.step_calls or {}) do
		calls = calls or {}
		calls[call] = { line = false }
	end
	for _, done in ipairs(model.finished or {}) do
		if calls and calls[done.call] then
			calls[done.call].body = finished_line(done.call, done.steps)
		end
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
		local current = step.status == "in_progress"
		table.insert(lines, ui.row({ check(step.status == "done", tostring(at), current), current and ui.text(step.text) or ui.toned(step.text, "neutral") }))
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
	local inks, on = {}, nil
	for at, step in ipairs(list) do
		if step.status == "in_progress" then
			on = at
		end
		table.insert(inks, step.status == "done" and "good" or step.status == "in_progress" and "warn" or "neutral")
	end
	local lead = { ui.pips(inks) }
	if finished then
		table.insert(lead, ui.toned(#list .. " of " .. #list, "good", true))
		table.insert(lead, ui.toned("all done", "good"))
	else
		table.insert(lead, ui.toned((on or steps.done(list)) .. " of " .. #list, "warn", true))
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
			model.steps = list
			model.ended = nil
			model.step_calls = model.step_calls or array({})
			table.insert(model.step_calls, env.run.call)
			-- A list all done leaves its line where this call is; sent
			-- again, the line moves here.
			if steps.done(list) == #list and #list > 0 then
				model.finished = model.finished or array({})
				local last = model.finished[#model.finished]
				local same = last ~= nil and #last.steps == #list
				for at, step in ipairs(list) do
					same = same and last.steps[at].text == step.text
				end
				if same then
					table.remove(model.finished)
				end
				table.insert(model.finished, { call = env.run.call, steps = list })
			end
			return { steps = #list, done = steps.done(list) }
		end,
		-- How far the list is; its line shows only where a view leaves it
		-- one (ADR 0064).
		step = function(input)
			local counted = input.result
			return { receipt = { ui.receipt.measure(counted.done .. " of " .. counted.steps .. " done") } }
		end,
	},
}

return heiko.plugin({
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
