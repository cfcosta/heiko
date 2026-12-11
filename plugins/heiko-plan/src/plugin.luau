-- heiko-plan: a run plans first, and works once the person approves the
-- plan (ADR 0085).
--
-- `/plan <task>` turns plan first on for the run. Until the person
-- approves the latest version of the plan, the run may read, search and
-- ask, and every other call is refused. The model proposes the plan with
-- `plan_propose` and ends its turn; the person approves that version,
-- writes their own in its place, or turns plan first off. An approval
-- names one version: a new version, the model's or the person's, waits
-- for its own. The plan is the run's state, kept with the run in its
-- store and drawn on the phone as it is.
local heiko = require("heiko")
local ui = heiko.ui
local plan = require("plan")

-- The plan's state as the icon shows it.
local ICON = { drafting = "working", proposed = "ask", approved = "done" }

-- Who wrote a version, in words.
local function whose(version)
	return version.by == "you" and "by you" or "by the agent"
end

-- The header of the banner and of the inspector's section.
local function headline(state)
	local latest = plan.latest(state)
	if state.state == "drafting" or latest == nil then
		return "Plan first · no plan yet"
	elseif state.state == "approved" then
		return "Plan v" .. latest.n .. " approved"
	end
	return "Plan v" .. latest.n .. " waits for your approval"
end

local function button(label, action, args, kind)
	return ui.button(label, action, args, kind, nil, "small")
end

-- The editor, put in the banner while the person writes a version.
local function editor()
	return ui.stack({
		ui.input(plan.EDITOR, { multiline = true, placeholder = "The plan's steps, one per line" }),
		ui.row({
			button("Save as a new version", "save", nil, "primary"),
			button("Cancel", "cancel_edit", nil, "plain"),
		}),
	})
end

-- Above the transcript while plan first is on: where the plan stands, the
-- latest version while it waits, and what the person can do now.
local function banner(state, editing)
	local latest = plan.latest(state)
	local title = ui.rich("**" .. heiko.text.escape_rich(headline(state)) .. "**")
	local body = { title }
	if latest ~= nil and state.state ~= "approved" and not editing then
		table.insert(body, ui.toned(whose(latest), "neutral"))
		table.insert(body, ui.markdown(latest.text))
	elseif state.state == "drafting" then
		table.insert(body, ui.toned("The agent reads and asks until it proposes a plan.", "neutral"))
	end
	if editing then
		table.insert(body, editor())
	else
		local actions = {}
		if state.state == "proposed" and latest ~= nil then
			table.insert(actions, button("Approve v" .. latest.n, "approve", { version = latest.n }, "primary"))
		end
		if latest ~= nil then
			table.insert(actions, button("Edit", "edit", nil, "plain"))
		end
		table.insert(actions, button("Turn off", "stop", nil, "ghost"))
		table.insert(body, ui.row(actions))
	end
	return ui.row({ ui.status(ICON[state.state], nil, headline(state)), ui.stack(body) })
end

-- The inspector's section: every version kept, newest first, the one
-- approved marked; the newest open.
local function section(state, env)
	local rows = { ui.header("Plan", { meta = #(state.versions or {}) }) }
	local versions = state.versions or {}
	if #versions == 0 then
		table.insert(rows, ui.empty("No plan yet."))
	end
	for at = #versions, 1, -1 do
		local one = versions[at]
		local lead = state.approved == one.n and { ui.status("done", nil, "approved") } or nil
		local id = env.run.id .. "-plan-v" .. one.n
		table.insert(
			rows,
			ui.section(
				id,
				"v" .. one.n .. " · " .. whose(one),
				{ ui.markdown(one.text) },
				{ open = at == #versions, small = true, lead = lead }
			)
		)
	end
	return ui.stack(rows)
end

-- The model's call, as a step (ADR 0064): the version it made, that it
-- waits, and the plan under them.
local function step(input)
	local made = input.result
	return {
		subject = "v" .. made.version,
		receipt = { ui.receipt.stamp("waits for approval", "warn") },
		body = ui.form.tree(ui.markdown(made.plan)),
	}
end

local function propose(args, model, env)
	local state = plan.state(model)
	if not plan.on(state) then
		error("Plan first is off in this run: go on without a plan", 0)
	end
	local text, why = plan.text(args.plan)
	if text == nil then
		error(why, 0)
	end
	state = plan.step(model, { event = "propose", text = text, by = "agent", at = env.now.unix })
	local latest = plan.latest(state)
	return heiko.reply(
		"Plan v" .. latest.n .. " waits for the person's approval. End your turn now, and change nothing until it is approved.",
		{ version = latest.n, plan = text }
	)
end

-- Sends `text` on: into the turn going, or as the run's next message.
local function go_on(text, env)
	if env.run ~= nil and env.run.live then
		heiko.give(heiko.cmd.interface("steer", { text = text }))
	else
		heiko.give(heiko.cmd.interface("send", { text = text }))
	end
end

return heiko.plugin({
	-- The editor's text reaches Save as `args.drafts`.
	drafts = { plan.EDITOR },

	tools = {
		[plan.TOOL] = {
			kind = "people",
			description = "Propose your plan to the person, while plan first is on: the steps you will take, in order, in Markdown. "
				.. "Then end your turn and wait: nothing but reading, searching and asking runs until the person approves this version. "
				.. "Proposing again makes a new version, which waits for its own approval.",
			parameters = {
				type = "object",
				properties = {
					plan = { type = "string", description = "The plan, in Markdown: what you will change, and how you will check it." },
				},
				required = { "plan" },
				additionalProperties = false,
			},
			call = propose,
			step = step,
		},
	},

	-- As a message comes in: `/plan <task>` turns plan first on, and the
	-- model gets the task; while it is on, the model is told how it works.
	start = function(input, model)
		local task = plan.parse(heiko.values.opt(input.input))
		if task ~= nil then
			plan.step(model, { event = "start", task = task ~= "" and task or nil })
			return heiko.start({ input = plan.start_input(task), instructions = plan.INSTRUCTIONS })
		end
		if plan.on(plan.state(model)) then
			return heiko.start({ instructions = plan.INSTRUCTIONS })
		end
		return nil
	end,

	-- Before a call: while the plan waits, only reading, searching and
	-- asking run.
	before_tool = function(call, model)
		local why = plan.refusal(plan.state(model), call.name, call.kind)
		if why ~= nil then
			return heiko.block(why)
		end
		return nil
	end,

	actions = {
		-- `{ version }`: approves that version, if it is still the latest
		-- and waits, and sends the run on with its text.
		approve = function(args, model, env)
			local wanted = tonumber(args.version)
			local state = plan.step(model, { event = "approve", version = wanted })
			if state.state ~= "approved" or state.approved ~= wanted then
				local latest = plan.latest(state)
				heiko.give(heiko.cmd.interface("alert", {
					title = "The plan changed",
					message = latest and ("Plan v" .. latest.n .. " is the latest: read it, then approve it.")
						or "There is no plan to approve yet.",
				}))
				return nil
			end
			go_on(plan.approved_input(plan.latest(state)), env)
			return nil
		end,
		-- Opens the editor on the latest version.
		edit = function(_, model)
			local latest = plan.latest(plan.state(model))
			if latest == nil then
				return nil
			end
			model.editing = true
			heiko.give(heiko.cmd.interface("draft", { id = plan.EDITOR, text = latest.text }))
			return nil
		end,
		-- The editor's text becomes a new version, by the person: it waits
		-- for approval as any other.
		save = function(args, model, env)
			local drafts = args.drafts or env.drafts or {}
			local text, why = plan.text(drafts[plan.EDITOR])
			if text == nil then
				heiko.give(heiko.cmd.interface("alert", { title = "The plan is empty", message = why }))
				return nil
			end
			local latest = plan.latest(plan.state(model))
			model.editing = nil
			heiko.give(heiko.cmd.interface("draft", { id = plan.EDITOR, text = "" }))
			if latest ~= nil and latest.text == text then
				return nil
			end
			plan.step(model, { event = "propose", text = text, by = "you", at = env.now.unix })
			return nil
		end,
		cancel_edit = function(_, model)
			model.editing = nil
			heiko.give(heiko.cmd.interface("draft", { id = plan.EDITOR, text = "" }))
			return nil
		end,
		-- Plan first off: calls go free.
		stop = function(_, model)
			plan.step(model, { event = "stop" })
			model.editing = nil
			return nil
		end,
	},

	commands = {
		plan = {
			description = "Plan first: the agent proposes a plan, and works once you approve it",
			args = "<task>",
			icon = "draft",
			run = function(text, model, env)
				local task = heiko.text.trim(text or "")
				if env.run ~= nil and env.run.live then
					plan.step(model, { event = "start", task = task ~= "" and task or nil })
					heiko.give(heiko.cmd.interface("steer", { text = plan.start_input(task) }))
					return nil
				end
				heiko.give(heiko.cmd.interface("send", { text = plan.COMMAND .. " " .. task }))
				return nil
			end,
		},
	},

	view = function(state, env)
		local s = plan.state(state)
		if not plan.on(s) then
			return {}
		end
		local latest = plan.latest(s)
		local line = string.lower(string.sub(headline(s), 1, 1)) .. string.sub(headline(s), 2)
		return {
			status = ui.status_line(line),
			banner = banner(s, state.editing == true),
			inspector = section(s, env),
			row = {
				line = line,
				icon = "draft",
				tone = s.state == "proposed" and "warn" or nil,
				count = latest and ("v" .. latest.n) or nil,
				waits = plan.waits(s),
			},
		}
	end,
})
