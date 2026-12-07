-- `heiko.now`, `heiko.now_ms`, and `heiko.time`: the time a hook runs at
-- and host local-time formatting/parsing, awaited.

return function(heiko)

-- The time of the step, in Unix seconds, from the `env` a hook is
-- given: the host's clock, which a test sets.
function heiko.now(env)
	return env.now.unix
end

-- The time of the step, in milliseconds since 1970, from `env.now`.
function heiko.now_ms(env)
	return env.now.ms or (env.now.unix * 1000)
end

-- Awaited host local-time helpers (`heiko.cmd.time`).
local time = {}
heiko.time = time

-- Formats Unix seconds `at` in the host's local time as `YYYY-MM-DD HH:MM`.
function time.format(at)
	return heiko.await(heiko.cmd.time.format(at))
end

-- Parses local `YYYY-MM-DD HH:MM` text into Unix seconds, or nil.
function time.parse(text)
	return heiko.await(heiko.cmd.time.parse(text))
end

-- Parses a duration (`90m`, `2h`, `3d`) into seconds, or nil.
function time.duration(text)
	return heiko.await(heiko.cmd.time.duration(text))
end

-- Wake-up horizon bounds, in seconds from `now`.
time.SOONEST = 60
time.FURTHEST = 366 * 86400

local SCALES = { s = 1, m = 60, h = 3600, d = 86400 }

-- Maximum digit string for each unit that fits in signed 64-bit seconds
-- (`i64::MAX / scale`), matching `heiko_clock::duration`.
local MAX_DIGITS_FOR_UNIT = {
	s = "9223372036854775807",
	m = "153722867280912930",
	h = "2562047788015215",
	d = "106751991167300",
}

local function digits_le(a, b)
	if #a ~= #b then
		return #a < #b
	end
	return a <= b
end

-- Pure duration parser (`60s`, `15m`, `2h`, `3d`) returning whole positive
-- seconds, or nil if invalid or out of signed 64-bit range.
function time.parse_duration(text)
	if type(text) ~= "string" then
		return nil
	end
	local s = heiko.text.trim(text)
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
	if normalized == "" or not digits_le(normalized, max_digits) then
		return nil
	end
	local count = tonumber(normalized)
	if count == nil or count <= 0 then
		return nil
	end
	return count * scale
end

-- Whether `name` can name a wake-up or schedule: lowercase ASCII letters,
-- digits, `-` and `_`, starting with a letter, 1..40 bytes.
function time.valid_wake_name(name)
	return type(name) == "string"
		and #name >= 1
		and #name <= 40
		and string.match(name, "^[a-z][a-z0-9_-]*$") ~= nil
end

-- Validates that `at` falls within `[now + SOONEST, now + FURTHEST]` (skipping
-- the `SOONEST` check when `check_soonest == false`), returning nil when valid
-- or the refusal string otherwise. `shown` may be a string or a `function(at)`.
function time.check_horizon(at, now, shown, check_soonest)
	if check_soonest ~= false and at < now + time.SOONEST then
		local label = type(shown) == "function" and shown(at) or tostring(shown or at)
		return "That is " .. tostring(label) .. ": a minute from now is the soonest"
	end
	if at > now + time.FURTHEST then
		return "A year ahead is the furthest"
	end
	return nil
end

end
