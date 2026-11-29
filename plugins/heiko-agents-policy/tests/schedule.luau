-- Schedule and plan validation tests for `heiko-agents-policy` (ADR 0070).
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local schedule = require("schedule")

-- 2026-10-12T00:00:00Z, a Monday's midnight in UTC.
local MONDAY = 1791763200
local DAY = 86400

local function utc_week(after: number): ({ number }, { number })
	local midnight = after - ((after - MONDAY) % DAY)
	local day_offset = math.floor((midnight - MONDAY) / DAY)
	local midnights, weekdays = {}, {}
	for d = 0, 7 do
		table.insert(midnights, midnight + d * DAY)
		table.insert(weekdays, (day_offset + d) % 7)
	end
	return midnights, weekdays
end

t.case("duration parses positive units and rejects invalid or short intervals", function()
	t.equal(schedule.duration("60s"), 60)
	t.equal(schedule.duration(" 15m "), 900)
	t.equal(schedule.duration("2h"), 7200)
	t.equal(schedule.duration("1d"), 86400)
	t.equal(schedule.duration("0m"), nil)
	t.equal(schedule.duration("-5m"), nil)
	t.equal(schedule.duration("10w"), nil)
	t.equal(schedule.duration("999999999999999999d"), nil)
end)

t.case("time_of_day parses HH:MM within 24h", function()
	t.equal(schedule.time_of_day("00:00"), 0)
	t.equal(schedule.time_of_day("9:05"), 9 * 3600 + 5 * 60)
	t.equal(schedule.time_of_day("23:59"), 23 * 3600 + 59 * 60)
	t.equal(schedule.time_of_day("24:00"), nil)
	t.equal(schedule.time_of_day("12:60"), nil)
	t.equal(schedule.time_of_day("9"), nil)
end)

t.case("next_due enforces minimum interval and weekday selection", function()
	local r = t.run({})
	local bad = r:agent_policy("next_due", { every = "30s", after = MONDAY, day_midnights = {}, day_weekdays = {} })
	t.equal(string.find(bad.error, "shorter than a minute", 1, true) ~= nil, true)

	-- Monday 10:00 UTC, schedule at 09:00 on Wed & Fri -> Wednesday 09:00 UTC.
	local after = MONDAY + 10 * 3600
	local midnights, weekdays = utc_week(after)
	local due = r:agent_policy("next_due", {
		at = "09:00",
		days = { "Wed", "Fri" },
		after = after,
		day_midnights = midnights,
		day_weekdays = weekdays,
	})
	t.equal(due.next, MONDAY + 2 * DAY + 9 * 3600)
end)

t.case("validate_plan enforces name, note, bounds, declared collision, and max count", function()
	local r = t.run({})
	local midnights, weekdays = utc_week(MONDAY)
	local ok = r:agent_policy("validate_plan", {
		name = "follow-up_1",
		note = "check PR",
		["in"] = "2h",
		on_example = "2026-10-13 00:00",
		now = MONDAY,
		declared_triggers = { "morning" },
		current_count = 0,
		replacing = false,
		day_midnights = midnights,
		day_weekdays = weekdays,
	})
	t.equal(ok.name, "follow-up_1")
	t.equal(ok.next, MONDAY + 7200)
	t.equal(ok.when.kind, "once")

	local dup = r:agent_policy("validate_plan", {
		name = "morning",
		note = "hi",
		["in"] = "2h",
		on_example = "2026-10-13 00:00",
		now = MONDAY,
		declared_triggers = { "morning" },
		current_count = 0,
		replacing = false,
		day_midnights = midnights,
		day_weekdays = weekdays,
	})
	t.equal(string.find(dup.error, "trigger of yours already", 1, true) ~= nil, true)

	local full = r:agent_policy("validate_plan", {
		name = "extra",
		note = "hi",
		["in"] = "2h",
		on_example = "2026-10-13 00:00",
		now = MONDAY,
		declared_triggers = {},
		current_count = 100,
		replacing = false,
		day_midnights = midnights,
		day_weekdays = weekdays,
	})
	t.equal(string.find(full.error, "100 scheduled", 1, true) ~= nil, true)
end)

t.property("interval catch-up moves strictly past now on exact interval multiples", function(draw)
	local every = draw(g.integers({ min = 60, max = 2 * DAY }))
	local due = draw(g.integers({ min = 1000000, max = 2000000000 }))
	local late = draw(g.integers({ min = -every, max = 10 * every }))
	local now = due + late

	local expected = due + every
	while expected <= now do
		expected += every
	end

	local out = schedule.next_due({
		every = tostring(every) .. "s",
		after = now,
		fired_due = due,
		day_midnights = {},
		day_weekdays = {},
	})
	t.equal(out.next, expected)
	t.equal(out.next > now, true)
	t.equal(out.next > due, true)
end, { cases = 60 })

t.property("daily schedule lands strictly after reference time on an allowed weekday", function(draw)
	local hour = draw(g.integers({ min = 0, max = 23 }))
	local minute = draw(g.integers({ min = 0, max = 59 }))
	local after = MONDAY + draw(g.integers({ min = 0, max = 14 * DAY }))
	local all_days = { "Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun" }
	local mask = draw(g.integers({ min = 1, max = 127 }))
	local days = {}
	local allowed = {}
	for i = 0, 6 do
		if bit32.band(mask, bit32.lshift(1, i)) ~= 0 then
			table.insert(days, all_days[i + 1])
			allowed[i] = true
		end
	end
	local midnights, weekdays = utc_week(after)
	local out = schedule.next_due({
		at = string.format("%02d:%02d", hour, minute),
		days = days,
		after = after,
		day_midnights = midnights,
		day_weekdays = weekdays,
	})
	t.equal(out.next > after, true)
	t.equal(out.next <= after + 7 * DAY, true)
	local wd = math.floor((out.next - MONDAY) / DAY) % 7
	t.equal(allowed[wd], true)
	t.equal((out.next - MONDAY) % DAY, hour * 3600 + minute * 60)
end, { cases = 60 })
