-- A chat's wake-ups (ADR 0039): their names, the message a chat wakes
-- on, and that message read back.
local heiko = require("heiko")

local wake = {}

-- The most a chat may have waiting: one that schedules in a loop stops
-- here.
wake.MAX_WAITING = 100

-- The soonest a wake-up may be, and the furthest, in seconds from now.
wake.SOONEST = heiko.time.SOONEST
wake.FURTHEST = heiko.time.FURTHEST

-- How long a turn that did not start waits to be tried again.
wake.RETRY = 30

-- Why a sub-agent's `schedule` refuses, in words for the model.
wake.SUB_AGENTS = "A sub-agent ends and lands, so nothing would wake it: "
	.. "say in your answer what should be looked at later, and when, for the "
	.. "chat that started you to schedule."

-- Why repeating is refused, in words for the model.
wake.NO_REPEATS = "A chat wakes itself once: repeating is for agents. "
	.. "Schedule the next time when this one comes, or make an agent (/agent) "
	.. "for work that should keep going on its own."

-- Whether `name` can name a wake-up: lower-case letters, digits, `-` and
-- `_`, starting with a letter, at most 40.
wake.valid_name = heiko.time.valid_wake_name

-- Where the chat `run`'s wake-ups are in the store, and the one `name`.
function wake.prefix(run)
	return "wake/" .. run .. "/"
end

function wake.key(run, name)
	return wake.prefix(run) .. name
end

-- Soonest first; by name when two come due at once.
function wake.sort(list)
	table.sort(list, function(a, b)
		if a.at ~= b.at then
			return a.at < b.at
		end
		return a.name < b.name
	end)
	return list
end

-- The message a chat wakes on: one block per wake-up that came due, its
-- name and when (`due`, in the host's local time), then its note.
--
--     [scheduled · recheck · 2026-10-13 09:30]
--     Did #412 merge? If not, look at what its review asks.
function wake.message(woken)
	local blocks = {}
	for _, one in ipairs(woken) do
		table.insert(blocks, "[scheduled · " .. one.name .. " · " .. one.due .. "]\n" .. one.note)
	end
	return table.concat(blocks, "\n\n")
end

-- `text` as the wake-ups of a message heiko wrote, `{ name, due, note }`
-- each, if it is one; nil when it is not.
function wake.parse(text)
	local woken = {}
	for line in string.gmatch(text .. "\n", "([^\n]*)\n") do
		local name, due = string.match(line, "^%[scheduled · (.-) · (.-)%]$")
		if name then
			table.insert(woken, { name = name, due = due, note = "" })
		elseif #woken == 0 then
			return nil
		else
			local last = woken[#woken]
			if last.note ~= "" then
				last.note ..= "\n"
			end
			last.note ..= line
		end
	end
	if #woken == 0 then
		return nil
	end
	for _, one in ipairs(woken) do
		one.note = heiko.text.trim_end(one.note)
	end
	return woken
end

-- A wake-up's lifecycle as a machine (ADR 0054): none yet, waiting for
-- its time, or gone, as it woke its chat or was cancelled. `waiting`
-- holds the record the store keeps; who made it is `by`, the model's
-- `schedule` (`agent`) or the person's form (`you`). A reschedule moves
-- only its time: its name, note and maker stay, so a note the model left
-- itself is never rewritten by moving it. One that woke or was cancelled
-- takes no reschedule: the person schedules anew.
local function waiting(_, e)
	return { state = "waiting", run = e.run, name = e.name, note = e.note, at = e.at, made = e.made, by = e.by }
end

local function unchanged(s)
	return s
end

wake.machine = heiko.machine({
	states = {
		none = {},
		waiting = { "run", "name", "note", "at", "made", "by" },
		woken = { "name" },
		cancelled = { "name" },
	},
	initial = { state = "none" },
	strict = true,
	on = {
		-- Scheduling a name again replaces what it had.
		schedule = { ["*"] = waiting },
		reschedule = {
			waiting = function(s, e)
				return { state = "waiting", run = s.run, name = s.name, note = s.note, at = e.at, made = s.made, by = s.by }
			end,
			["none|woken|cancelled"] = unchanged,
		},
		cancel = {
			waiting = function(s)
				return { state = "cancelled", name = s.name }
			end,
			["none|woken|cancelled"] = unchanged,
		},
		-- Its time came and its chat's turn started.
		wake = {
			waiting = function(s, e)
				if s.at > e.now then
					return s
				end
				return { state = "woken", name = s.name }
			end,
			["none|woken|cancelled"] = unchanged,
		},
	},
})

-- The machine's state of the record `one` the store holds, or of none.
function wake.state_of(one)
	if one == nil then
		return wake.machine.initial
	end
	return {
		state = "waiting",
		run = one.run,
		name = one.name,
		note = one.note,
		at = one.at,
		made = one.made,
		by = one.by or "agent",
	}
end

-- The record the store keeps of `state`: nil unless it waits.
function wake.record_of(state)
	if state.state ~= "waiting" then
		return nil
	end
	return { run = state.run, name = state.name, note = state.note, at = state.at, made = state.made, by = state.by }
end

-- The name the person's next follow-up gets in the chat whose wake-ups
-- are `taken` (by name): `follow-up`, then `follow-up-2` and on.
function wake.next_name(taken)
	if not taken["follow-up"] then
		return "follow-up"
	end
	local n = 2
	while taken["follow-up-" .. n] do
		n += 1
	end
	return "follow-up-" .. n
end

-- The ids of the person's form's inputs.
wake.NOTE_INPUT = "heiko-schedule-note"
wake.WHEN_INPUT = "heiko-schedule-when"

-- The quick times the form offers, in seconds from now.
wake.QUICK = {
	{ label = "In 1 hour", seconds = 3600 },
	{ label = "In 3 hours", seconds = 3 * 3600 },
	{ label = "Tomorrow", seconds = 86400 },
}

return wake
