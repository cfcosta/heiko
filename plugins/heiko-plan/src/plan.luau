-- A run's plan, first (ADR 0085): the lifecycle as a machine, the words
-- the model and the person read, and what a call may do while the plan
-- waits.
--
-- A plan is a list of versions, each kept whole and never changed: the
-- model proposes one, the person may write one in its place, and an
-- approval names one version by its number. Only the latest version can
-- be approved, and an approval holds only while that version is still
-- the latest: any new version, the model's or the person's, waits for
-- its own.
local heiko = require("heiko")

local plan = {}

-- The longest a version may be, in characters.
plan.MAX_CHARS = 20000

-- How many versions a run keeps: older ones go, their numbers with them.
plan.KEPT = 20

-- The command that turns plan first on, and the input id of the editor.
plan.COMMAND = "/plan"
plan.EDITOR = "heiko-plan-editor"

-- What a call may do while the plan waits: read, search, and speak with
-- the person. Everything else (a change, a command, the web) waits for
-- the approval. A tool no one gave a kind to waits too.
plan.FREE = { look = true, search = true, people = true }

-- The tool that proposes a plan.
plan.TOOL = "plan_propose"

-- What the model is told on every turn while plan first is on: the same
-- words each time, so the prompt's prefix stays.
plan.INSTRUCTIONS = "Plan first is on in this run. Until the person approves your latest plan, "
	.. "you may only read, search and ask: changes, commands and the web are refused. "
	.. "When you know enough, write the plan with `"
	.. plan.TOOL
	.. "`, then end your turn and wait. "
	.. "Once the person approves it you get its approved text: carry out that version. "
	.. "If it has to change, propose the new version and wait again; "
	.. "an approval holds only for the version it names."

-- The versions with `e`'s added last, numbered after the latest, and at
-- most `plan.KEPT` of them.
local function grown(versions, e)
	local list = array({})
	for _, one in ipairs(versions or {}) do
		table.insert(list, one)
	end
	local last = list[#list]
	table.insert(list, { n = last and last.n + 1 or 1, text = e.text, by = e.by, at = e.at })
	while #list > plan.KEPT do
		table.remove(list, 1)
	end
	return list
end

-- An event a state takes and stays as it is: a second `/plan`, a stale
-- Approve, a proposal while plan first is off.
local function unchanged(s)
	return s
end

local function proposed(s, e)
	return { state = "proposed", task = s.task, versions = grown(s.versions, e) }
end

plan.machine = heiko.machine({
	-- `task` is what the person asked with `/plan`; `versions` the plan's
	-- versions, oldest first; `approved` the number of the one approved.
	states = {
		off = {},
		drafting = { "task?", "versions" },
		proposed = { "task?", "versions" },
		approved = { "task?", "versions", "approved" },
	},
	initial = { state = "off" },
	strict = true,
	on = {
		-- `/plan`: on, with no plan yet. A run already planning keeps its
		-- plan.
		start = {
			off = function(_, e)
				return { state = "drafting", task = e.task, versions = array({}) }
			end,
			["drafting|proposed|approved"] = unchanged,
		},
		-- A new version, by the model (`by = "agent"`) or the person
		-- (`by = "you"`): it waits, and so does any approval.
		propose = {
			["drafting|proposed|approved"] = proposed,
			off = unchanged,
		},
		-- The person approves version `version`: only the latest, and only
		-- while it waits. An Approve drawn for an older version changes
		-- nothing, and neither does one for a plan approved already.
		approve = {
			proposed = function(s, e)
				local latest = s.versions[#s.versions]
				if latest == nil or e.version ~= latest.n then
					return s
				end
				return { state = "approved", task = s.task, versions = s.versions, approved = latest.n }
			end,
			["off|drafting|approved"] = unchanged,
		},
		-- The person turns plan first off: calls go free again.
		stop = {
			["*"] = function()
				return { state = "off" }
			end,
		},
	},
})

-- The plan's state in `model`, or the machine's first.
function plan.state(model)
	return model.plan or plan.machine.initial
end

-- Steps the plan in `model` with `event`, and returns the state after.
function plan.step(model, event)
	model.plan = plan.machine:step(plan.state(model), event)
	return model.plan
end

-- The latest version, if any.
function plan.latest(state)
	local versions = state.versions or {}
	return versions[#versions]
end

-- The version numbered `n`, if it is kept.
function plan.version(state, n)
	for _, one in ipairs(state.versions or {}) do
		if one.n == n then
			return one
		end
	end
	return nil
end

-- Whether plan first is on.
function plan.on(state)
	return state.state ~= "off"
end

-- Whether calls are free: plan first is off, or the latest version is
-- the one approved.
function plan.free(state)
	if state.state == "off" then
		return true
	end
	local latest = plan.latest(state)
	return state.state == "approved" and latest ~= nil and state.approved == latest.n
end

-- Why a call of `kind` named `name` is refused now, or nil when it may
-- run.
function plan.refusal(state, name, kind)
	if plan.free(state) or name == plan.TOOL or (kind ~= nil and plan.FREE[kind]) then
		return nil
	end
	local latest = plan.latest(state)
	if latest == nil then
		return "Plan first is on: `"
			.. name
			.. "` waits for an approved plan. Read what you need, propose the plan with `"
			.. plan.TOOL
			.. "`, and end your turn."
	end
	return "Plan first is on: `"
		.. name
		.. "` waits until the person approves plan v"
		.. latest.n
		.. ". End your turn and wait for their answer."
end

-- `text` as `/plan <task>`: the task, which may be empty; nil when it is
-- not the command.
function plan.parse(text)
	if type(text) ~= "string" then
		return nil
	end
	local trimmed = heiko.text.trim(text)
	if trimmed == plan.COMMAND then
		return ""
	end
	local rest = string.match(trimmed, "^/plan%s+(.*)$")
	if rest == nil then
		return nil
	end
	return heiko.text.trim(rest)
end

-- The message the model gets in place of `/plan <task>`.
function plan.start_input(task)
	if task == "" then
		return "Plan first: before you change anything, find out what is needed and propose a plan with `"
			.. plan.TOOL
			.. "`."
	end
	return task .. "\n\nPlan first: before you change anything, propose a plan with `" .. plan.TOOL .. "`."
end

-- The message that carries out an approved version: its number and its
-- text, which may be the person's own.
function plan.approved_input(version)
	local whose = version.by == "you" and " (written by the person)" or ""
	return "The person approved plan v"
		.. version.n
		.. whose
		.. ". Carry out this version:\n\n"
		.. version.text
end

-- A plan's text, checked: trimmed, not empty, not too long; or nil and
-- why.
function plan.text(raw)
	local text = heiko.text.trim(tostring(raw or ""))
	if text == "" then
		return nil, "A plan needs its steps: write them out"
	end
	if #text > plan.MAX_CHARS then
		return nil, "A plan is at most " .. plan.MAX_CHARS .. " characters: say it shorter"
	end
	return text
end

-- What the inbox says of a run whose plan waits, with Approve as the
-- plugin's answer on its card.
function plan.waits(state)
	if state.state ~= "proposed" then
		return nil
	end
	local latest = plan.latest(state)
	if latest == nil then
		return nil
	end
	return {
		line = "Plan v" .. latest.n .. " waits for your approval",
		prompt = "Approve plan v" .. latest.n .. "?",
		answer = {
			label = "Approve v" .. latest.n,
			action = "approve",
			args = { version = latest.n },
			said = "You approved plan v" .. latest.n,
		},
	}
end

return plan
