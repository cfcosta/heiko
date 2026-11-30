-- Times as heiko-issues keeps them, seconds since 1970 in UTC, and as beads
-- writes them, `2026-11-05T14:00:00Z`, backed by the host's `rfc3339` (`jiff`).

local time = {}

-- `unix` as `YYYY-MM-DDTHH:MM:SSZ`.
function time.iso(unix)
	return rfc3339.format(math.floor(unix))
end

-- `text`, a date (`2026-11-10`) or an RFC 3339 / ISO-8601 time
-- (`2026-11-10T09:00:00Z`, with timezone offsets respected and fractional
-- seconds dropped), as seconds since 1970; nil if it is neither.
function time.parse(text)
	if type(text) == "number" then
		return math.floor(text)
	end
	if type(text) ~= "string" then
		return nil
	end
	return rfc3339.parse(text)
end

return time
