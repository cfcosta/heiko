-- Schedule parsing, next-due calculation, and self-scheduled plan validation
-- for autonomous agents (ADR 0037, ADR 0070).

local M = {}

M.SHORTEST = 60
M.DAY = 86400
M.LONGEST = 366 * M.DAY
M.MAX_SCHEDULED = 100
M.MAX_TEXT = 4000

local WEEKDAYS = {
	Mon = 0,
	Tue = 1,
	Wed = 2,
	Thu = 3,
	Fri = 4,
	Sat = 5,
	Sun = 6,
}

local SCALES = {
	s = 1,
	m = 60,
	h = 3600,
	d = M.DAY,
}

-- Maximum digit string for each unit that fits in signed 64-bit seconds
-- (`i64::MAX / scale`), matching `heiko_clock::duration`.
local MAX_DIGITS_FOR_UNIT = {
	s = "9223372036854775807",
	m = "153722867280912930",
	h = "2562047788015215",
	d = "106751991167300",
}

local function trim(text: string): string
	local s = string.gsub(text, "^[ \t\n\r\v\f]+", "")
	s = string.gsub(s, "[ \t\n\r\v\f]+$", "")
	return s
end

local function digits_le(a: string, b: string): boolean
	if #a ~= #b then
		return #a < #b
	end
	return a <= b
end

-- Parses a positive duration string (`"15m"`, `"2h"`, `"1d"`, `"60s"`) into
-- whole seconds, or `nil` if invalid or out of signed 64-bit range.
function M.duration(text: string): number?
	local s = trim(text)
	if #s < 2 then
		return nil
	end
	local unit = string.sub(s, -1)
	local scale = SCALES[unit]
	local max_digits = MAX_DIGITS_FOR_UNIT[unit]
	if scale == nil or max_digits == nil then
		return nil
	end
	local digits = string.sub(s, 1, -2)
	if not string.match(digits, "^[0-9]+$") then
		return nil
	end
	local normalized = string.gsub(digits, "^0+", "")
	if normalized == "" then
		return nil
	end
	if not digits_le(normalized, max_digits) then
		return nil
	end
	local count = tonumber(normalized)
	if count == nil or count <= 0 then
		return nil
	end
	return count * scale
end

-- Parses `"HH:MM"` (`00:00`..`23:59`, optional leading zero) into seconds into
-- the local day, or `nil`.
function M.time_of_day(text: string): number?
	local s = trim(text)
	local h_str, m_str = string.match(s, "^([0-9]+):([0-9]+)$")
	if h_str == nil or m_str == nil then
		return nil
	end
	if #h_str > 2 or #m_str > 2 then
		return nil
	end
	local hours = tonumber(h_str)
	local minutes = tonumber(m_str)
	if hours == nil or minutes == nil then
		return nil
	end
	if hours < 0 or hours >= 24 or minutes < 0 or minutes >= 60 then
		return nil
	end
	return hours * 3600 + minutes * 60
end

-- Whether `name` can name a self-scheduled plan: lowercase ASCII letters,
-- digits, `-` and `_`, starting with a letter, at most 40 bytes.
function M.valid_name(name: string): boolean
	if #name < 1 or #name > 40 then
		return false
	end
	return string.match(name, "^[a-z][a-z0-9_-]*$") ~= nil
end

local function parse_schedule(every: string?, at: string?, days: { string }?): ({ [string]: any }?, string?)
	if every ~= nil and at == nil then
		local seconds = M.duration(every)
		if seconds == nil then
			return nil, "`" .. every .. '` is not a duration, like "15m"'
		end
		if seconds < M.SHORTEST then
			return nil, "`" .. every .. "` is shorter than a minute, the shortest a schedule may be"
		end
		return { kind = "every", seconds = seconds }, nil
	elseif every == nil and at ~= nil then
		local seconds = M.time_of_day(at)
		if seconds == nil then
			return nil, "`" .. at .. '` is not a time of day, like "09:00"'
		end
		local day_set: { [number]: boolean } = {}
		local has_days = false
		for _, day in ipairs(days or {}) do
			local idx = WEEKDAYS[day]
			if idx == nil then
				return nil, "`" .. tostring(day) .. "` is not a day"
			end
			day_set[idx] = true
			has_days = true
		end
		return { kind = "at", seconds = seconds, day_set = day_set, has_days = has_days }, nil
	else
		return nil, "a schedule is `every` or `at`"
	end
end

local function first_after(
	sched: { [string]: any },
	after: number,
	day_midnights: { number },
	day_weekdays: { number }
): number
	if sched.kind == "every" then
		return after + sched.seconds
	end
	local seconds = sched.seconds
	local day_set = sched.day_set
	local has_days = sched.has_days
	for i = 1, #day_midnights do
		local due = day_midnights[i] + seconds
		if due > after then
			if not has_days or day_set[day_weekdays[i]] then
				return due
			end
		end
	end
	return after + M.DAY
end

local function after_firing(
	sched: { [string]: any },
	due: number,
	now: number,
	day_midnights: { number },
	day_weekdays: { number }
): number
	if sched.kind == "every" then
		local elapsed = now - due
		local missed = if elapsed > 0 then math.floor(elapsed / sched.seconds) else 0
		return due + (missed + 1) * sched.seconds
	end
	local ref = if now > due then now else due
	return first_after(sched, ref, day_midnights, day_weekdays)
end

local function opt(v: any): any
	if v == nil or v == json.null then
		return nil
	end
	return v
end

-- Evaluates `agent_policy.next_due`.
function M.next_due(input: { [string]: any }): { [string]: any }
	local sched, err = parse_schedule(opt(input.every), opt(input.at), opt(input.days))
	if err ~= nil or sched == nil then
		return { error = err }
	end
	local after = math.floor(tonumber(input.after) or 0)
	local midnights = input.day_midnights or {}
	local weekdays = input.day_weekdays or {}
	local fired_due = opt(input.fired_due)
	if fired_due ~= nil then
		local fired = math.floor(tonumber(fired_due) or 0)
		return { next = after_firing(sched, fired, after, midnights, weekdays) }
	end
	return { next = first_after(sched, after, midnights, weekdays) }
end

-- Evaluates `agent_policy.validate_plan`.
function M.validate_plan(input: { [string]: any }): { [string]: any }
	local now = math.floor(tonumber(input.now) or 0)
	local name = trim(tostring(input.name or ""))
	if not M.valid_name(name) then
		return {
			error = "`"
				.. name
				.. "` cannot name a schedule: lower-case letters, digits, `-` and `_`, starting with a letter, at most 40",
		}
	end
	if name == "ask" then
		return { error = "`" .. name .. "` is a trigger of yours already: name it otherwise" }
	end
	for _, declared in ipairs(input.declared_triggers or {}) do
		if declared == name then
			return { error = "`" .. name .. "` is a trigger of yours already: name it otherwise" }
		end
	end
	local note = trim(tostring(input.note or ""))
	if note == "" then
		return { error = "Leave yourself a note: what to do then" }
	end
	local note_chars = utf8.len(note) or #note
	if note_chars > M.MAX_TEXT then
		return { error = "Keep the note under " .. tostring(M.MAX_TEXT) .. " characters" }
	end

	local after_str = opt(input["in"])
	local on_str = opt(input.on)
	local every_str = opt(input.every)
	local at_str = opt(input.at)
	local on_parsed = opt(input.on_parsed)
	local on_local = opt(input.on_local)
	local days = opt(input.days) or {}
	local midnights = input.day_midnights or {}
	local weekdays = input.day_weekdays or {}

	local count = (if after_str ~= nil then 1 else 0)
		+ (if on_str ~= nil then 1 else 0)
		+ (if every_str ~= nil then 1 else 0)
		+ (if at_str ~= nil then 1 else 0)
	if count ~= 1 then
		return {
			error = "Say when with one of `in` or `on`, for once, or `every` or `at`, for again and again",
		}
	end

	local when: { [string]: any }
	local next_at: number

	if after_str ~= nil then
		local seconds = M.duration(after_str)
		if seconds == nil then
			return { error = "`" .. tostring(after_str) .. '` is not a duration, like "2h"' }
		end
		if seconds > M.LONGEST then
			return { error = "A year ahead is the furthest" }
		end
		next_at = now + seconds
		when = { kind = "once", at = next_at }
	elseif on_str ~= nil then
		if on_parsed == nil then
			return {
				error = "`"
					.. tostring(on_str)
					.. '` is not a local date and time, like "'
					.. tostring(input.on_example or "")
					.. '"',
			}
		end
		next_at = math.floor(tonumber(on_parsed) or 0)
		when = { kind = "once", at = next_at }
	elseif every_str ~= nil then
		local seconds = M.duration(every_str)
		if seconds ~= nil and seconds > M.LONGEST then
			return { error = "A year ahead is the furthest" }
		end
		local sched, err = parse_schedule(every_str, nil, {})
		if err ~= nil or sched == nil then
			return { error = err }
		end
		next_at = first_after(sched, now, midnights, weekdays)
		when = { kind = "every", every = every_str }
	else
		local sched, err = parse_schedule(nil, at_str, days)
		if err ~= nil or sched == nil then
			return { error = err }
		end
		next_at = first_after(sched, now, midnights, weekdays)
		when = { kind = "daily", at = at_str, days = array(days) }
	end

	if when.kind == "once" and next_at < now + M.SHORTEST then
		local shown = tostring(on_local or tostring(next_at))
		return { error = "That is " .. shown .. ": a minute from now is the soonest" }
	end
	if next_at > now + M.LONGEST then
		return { error = "A year ahead is the furthest" }
	end
	if not input.replacing and (tonumber(input.current_count) or 0) >= M.MAX_SCHEDULED then
		return {
			error = "You have "
				.. tostring(M.MAX_SCHEDULED)
				.. " scheduled, the most you may: cancel some first",
		}
	end

	return {
		name = name,
		note = note,
		when = when,
		next = next_at,
	}
end

return M
