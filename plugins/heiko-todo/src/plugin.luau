-- heiko-todo: each chat's own ephemeral checklist, shown above the
-- composer while any step is left. Its steps head the calls made for
-- them in the chat (ADR 0073).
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

-- The step of the plan a call started, as the head its calls stand
-- under in the chat (ADR 0073): done unless the list still has it to
-- do. A call that left no step in progress ends the plan: its heading
-- has no words.
local function heading(model, call)
	local text = (model.heads or {})[call]
	-- The step the calls before it already stand under.
	if text == false then
		return nil
	end
	if text == nil then
		return { text = "" }
	end
	for _, step in ipairs(model.steps or {}) do
		if step.text == text and step.status ~= "done" then
			return { text = text, done = false }
		end
	end
	return { text = text, done = true }
end

-- A call that set the run's steps has no line: it is the head of the
-- calls made for the step it put in progress.
local function folded(model)
	local calls = nil
	for _, call in ipairs(model.step_calls or {}) do
		calls = calls or {}
		calls[call] = { line = false, heading = heading(model, call) }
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
			-- The step this call put in progress heads the calls after it.
			local current = steps.current(list)
			model.heads = model.heads or {}
			if current == nil then
				model.head = nil
			elseif current.text == model.head then
				model.heads[env.run.call] = false
			else
				model.heads[env.run.call] = current.text
				model.head = current.text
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
		-- A new message's calls stand under no step until one is set.
		model.head = nil
		return heiko.start({ instructions = PROMPT })
	end,
	run_end = function(_, model)
		model.ended = true
	end,
	view = function(model, env)
		return { band = band(model), doing = doing(model), calls = folded(model) }
	end,
})
