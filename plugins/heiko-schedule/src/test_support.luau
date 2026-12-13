-- Shared test fixtures and clock helpers for `plugins/heiko-schedule/tests/`.
-- Pure Luau with no top-level `heiko.test` access so non-test plugin loaders
-- can also load `src/` cleanly.
local heiko = require("heiko")

local M = {}

-- 2026-01-05 09:00 UTC, three hours east: 12:00 local.
M.NOW = "2026-01-05T09:00:00Z"
M.NOW_UNIX = 1767603600
M.OFFSET = 3 * 3600

function M.chat(spec)
	spec = spec or {}
	spec.id = spec.id or "r1"
	spec.now = spec.now or M.NOW
	spec.offset = spec.offset or M.OFFSET
	return heiko.test.run(spec)
end

-- `unix` as an ISO time, in UTC.
function M.iso(unix)
	local days, seconds = unix // 86400, unix % 86400
	local z = days + 719468
	local era = z // 146097
	local doe = z - era * 146097
	local yoe = (doe - doe // 1460 + doe // 36524 - doe // 146096) // 365
	local doy = doe - (365 * yoe + yoe // 4 - yoe // 100)
	local mp = (5 * doy + 2) // 153
	local d = doy - (153 * mp + 2) // 5 + 1
	local m = mp < 10 and mp + 3 or mp - 9
	local y = yoe + era * 400 + (m <= 2 and 1 or 0)
	return string.format(
		"%04d-%02d-%02dT%02d:%02d:%02dZ",
		y,
		m,
		d,
		seconds // 3600,
		seconds % 3600 // 60,
		seconds % 60
	)
end

return M
