-- The person's own follow-ups (issue #133): scheduled from the chat's
-- inspector, moved to another time, cancelled; a move keeps the note and
-- who made it, and one that woke or changed meanwhile is not moved. The
-- lifecycle is a machine, on hegel, against a model of the record.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local wake = require("wake")

-- 2026-01-05 09:00 UTC, three hours east: 12:00 local.
local NOW = "2026-01-05T09:00:00Z"
local OFFSET = 3 * 3600
local NOW_UNIX = 1767603600

local function chat(spec)
	spec = spec or {}
	spec.id = spec.id or "r1"
	spec.now = spec.now or NOW
	spec.offset = spec.offset or OFFSET
	return t.run(spec)
end

local function drafts(note, when)
	return { [wake.NOTE_INPUT] = note, [wake.WHEN_INPUT] = when }
end

t.machine_of("a follow-up moves only its time, and only while it waits", wake.machine, {
	events = {
		schedule = g.records({
			run = g.just("r1"),
			name = g.sampled_from({ "follow-up", "recheck" }),
			note = g.from_regex("[a-z ]{1,10}"),
			at = g.integers({ min = 100, max = 200 }),
			made = g.integers({ min = 0, max = 99 }),
			by = g.sampled_from({ "agent", "you" }),
		}),
		reschedule = g.records({ at = g.integers({ min = 100, max = 200 }) }),
		wake = g.records({ now = g.integers({ min = 90, max = 210 }) }),
	},
	weights = { schedule = 2, reschedule = 3, wake = 2, cancel = 1 },
	init = function()
		return { record = nil }
	end,
	event = function(model, e, after)
		local before = model.record
		if e.event == "schedule" then
			model.record = { name = e.name, note = e.note, at = e.at, by = e.by, made = e.made }
		elseif e.event == "reschedule" and before ~= nil then
			model.record = { name = before.name, note = before.note, at = e.at, by = before.by, made = before.made }
		elseif e.event == "cancel" then
			model.record = nil
		elseif e.event == "wake" and before ~= nil and before.at <= e.now then
			model.record = nil
		end
		if e.event == "reschedule" and after.state == "waiting" and before ~= nil then
			t.equal(after.note, before.note, "a move keeps the note")
			t.equal(after.by, before.by, "a move keeps who made it")
			t.equal(after.name, before.name, "a move keeps the name")
		end
	end,
	invariant = function(state, model)
		local record = wake.record_of(state)
		if model.record == nil then
			t.equal(record, nil, "nothing waits")
		else
			t.equal(record.at, model.record.at, "its time")
			t.equal(record.note, model.record.note, "its note")
			t.equal(record.by, model.record.by, "who made it")
		end
	end,
})

t.case("the person schedules a follow-up from the form", function()
	local run = chat({ kind = "chat" })
	t.equal(t.ui.has_text(run:view().inspector, "Schedule a follow-up"), true)
	run:action("compose", {})
	t.equal(run.state.composing, true)
	t.equal(t.ui.has_text(run:view().inspector, "In 1 hour"), true)
	run:action("create", { drafts = drafts("Did #415 get its second approval?", "2h") })
	local one = run.store["wake/r1/follow-up"]
	t.equal(one.at, NOW_UNIX + 7200)
	t.equal(one.by, "you")
	t.equal(one.note, "Did #415 get its second approval?")
	t.equal(run.state.composing, nil)
	t.equal(#run.state.waiting, 1)
	-- A quick choice instead of a typed time, and the next free name.
	run:action("compose", {})
	run:action("create", { seconds = 86400, drafts = drafts("Release notes", "") })
	t.equal(run.store["wake/r1/follow-up-2"].at, NOW_UNIX + 86400)
	t.equal(t.ui.has_text(run:view().inspector, "by you"), true)
end)

t.case("the form says what is missing or out of reach", function()
	local run = chat({ kind = "chat" })
	run:action("compose", {})
	run:action("create", { drafts = drafts("", "2h") })
	t.equal(run.interfaces[#run.interfaces].action, "alert")
	run:action("create", { drafts = drafts("Look", "") })
	t.equal(run.interfaces[#run.interfaces].action, "alert")
	run:action("create", { drafts = drafts("Look", "soonish") })
	t.contains(run.interfaces[#run.interfaces].args.message, "soonish")
	run:action("create", { drafts = drafts("Look", "30s") })
	t.equal(run.interfaces[#run.interfaces].action, "alert")
	run:action("create", { drafts = drafts("Look", "500d") })
	t.equal(run.interfaces[#run.interfaces].action, "alert")
	t.equal(run.store, {})
	t.equal(run.state.composing, true, "the form stays open")
	run:action("close_form", {})
	t.equal(run.state.composing, nil)
end)

t.case("rescheduling moves the time and keeps the note and maker", function()
	local run = chat({ kind = "chat" })
	run:tool("schedule", { name = "recheck", note = "Did #412 merge?", ["in"] = "2h" })
	run:action("reschedule_open", { name = "recheck" })
	t.equal(run.state.rescheduling, "recheck")
	t.equal(run.interfaces[#run.interfaces], { action = "draft", args = { id = wake.WHEN_INPUT, text = "2026-01-05 14:00" } })
	t.equal(t.ui.has_text(run:view().inspector, "Move"), true)
	run:action("reschedule", { name = "recheck", drafts = drafts(nil, "2026-01-06 09:30") })
	local one = run.store["wake/r1/recheck"]
	t.equal(one.at, 1767681000)
	t.equal(one.note, "Did #412 merge?")
	t.equal(one.by, "agent")
	t.equal(run.state.rescheduling, nil)
	t.equal(run.state.waiting[1].at, 1767681000)
	run:action("reschedule", { name = "recheck", seconds = 3600 })
	t.equal(run.store["wake/r1/recheck"].at, NOW_UNIX + 3600)
end)

-- The exact race the CAS is for: the job wakes the chat on it between
-- the person opening the move and pressing Move.
t.case("a follow-up that woke meanwhile is not moved back", function()
	local run = chat({ kind = "chat" })
	run:tool("schedule", { name = "recheck", note = "Did #412 merge?", ["in"] = "2h" })
	run:action("reschedule_open", { name = "recheck" })
	run.store["wake/r1/recheck"] = nil
	run:action("reschedule", { name = "recheck", seconds = 3600 })
	t.equal(run.store, {})
	t.equal(run.interfaces[#run.interfaces].action, "alert")
	t.equal(run.state.rescheduling, nil)
end)

t.case("a sub-agent offers no form", function()
	local run = chat({ kind = "sub_agent" })
	t.equal(run:view().inspector, nil)
	run:action("compose", {})
	t.equal(run.state.composing, nil)
end)

t.case("names for the person's follow-ups", function()
	t.equal(wake.next_name({}), "follow-up")
	t.equal(wake.next_name({ ["follow-up"] = true }), "follow-up-2")
	t.equal(wake.next_name({ ["follow-up"] = true, ["follow-up-2"] = true }), "follow-up-3")
end)
