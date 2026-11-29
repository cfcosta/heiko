-- Event batch formatting (`[events · N · span]`), one-line `heard` summary,
-- and agent-to-agent ping-pong hop counting (ADR 0037, ADR 0070).

local M = {}

M.INLINE_DATA = 8 * 1024
M.MAX_HOPS = 8

local VALID_KINDS = {
	schedule = true,
	command = true,
	poll = true,
	stream = true,
	mcp = true,
	message = true,
	version = true,
	answer = true,
	scheduled = true,
}

-- `seconds` since Unix epoch formatted as `HH:MM:SS` at `utc_offset` seconds.
function M.clock(seconds: number, utc_offset: number): string
	local shifted = seconds + utc_offset
	local of_day = shifted - math.floor(shifted / 86400) * 86400
	local h = math.floor(of_day / 3600)
	local m = math.floor((of_day % 3600) / 60)
	local s = math.floor(of_day % 60)
	return string.format("%02d:%02d:%02d", h, m, s)
end

-- Keeps a trigger or event id on one line and free of the ` · ` separator,
-- even where its edges meet the separators on either side.
function M.field(text: string): string
	local clean = string.gsub(text, "[\n\r]", " ")
	local padded = " " .. clean .. " "
	while string.find(padded, " · ", 1, true) ~= nil do
		padded = (string.gsub(padded, " · ", " "))
	end
	return string.sub(padded, 2, #padded - 1)
end

-- Cuts `text` to at most `limit` bytes without splitting a UTF-8 character.
local function cut_utf8(text: string, limit: number): string
	if #text <= limit then
		return text
	end
	local cut_at = limit + 1
	while cut_at > 1 do
		local b = string.byte(text, cut_at)
		if b == nil or b < 0x80 or b >= 0xC0 then
			break
		end
		cut_at -= 1
	end
	return string.sub(text, 1, cut_at - 1)
end

-- Encodes `data` as compact JSON, cutting at `M.INLINE_DATA` bytes on a UTF-8
-- character boundary with a note when longer.
function M.inline(data: any): string
	local encoded = json.encode(data)
	if #encoded <= M.INLINE_DATA then
		return encoded
	end
	return cut_utf8(encoded, M.INLINE_DATA) .. " … (cut: " .. tostring(#encoded) .. " bytes in all)"
end

-- One-line summary of what triggers a turn heard (consecutive duplicates
-- collapsed, matching Rust's `Vec::dedup`).
function M.heard(events: { { [string]: any } }): string
	local triggers = {}
	local prev = nil
	for _, ev in ipairs(events) do
		local trig = tostring(ev.trigger or "")
		if trig ~= prev then
			table.insert(triggers, trig)
			prev = trig
		end
	end
	if #events == 1 then
		return "heard " .. (triggers[1] or "")
	end
	return "heard " .. tostring(#events) .. " events: " .. table.concat(triggers, ", ")
end

-- Formats `events` at `utc_offset` into `{ message, heard }`.
function M.format_batch(input: { [string]: any }): { [string]: any }
	local events = input.events or {}
	local utc_offset = math.floor(tonumber(input.utc_offset) or 0)
	local from_at: number? = nil
	local to_at: number? = nil
	for _, ev in ipairs(events) do
		local at = math.floor(tonumber(ev.at) or 0)
		if from_at == nil or at < from_at then
			from_at = at
		end
		if to_at == nil or at > to_at then
			to_at = at
		end
	end
	local span = ""
	if from_at ~= nil and to_at ~= nil then
		local a = M.clock(from_at, utc_offset)
		local b = M.clock(to_at, utc_offset)
		span = if a ~= b then (a .. "–" .. b) else a
	end
	local parts = { "[events · " .. tostring(#events) .. " · " .. span .. "]" }
	for _, ev in ipairs(events) do
		local at = math.floor(tonumber(ev.at) or 0)
		table.insert(
			parts,
			"\n- "
				.. M.field(tostring(ev.trigger or ""))
				.. " · "
				.. tostring(ev.kind or "")
				.. " · "
				.. M.field(tostring(ev.id or ""))
				.. " · "
				.. M.clock(at, utc_offset)
				.. "\n  "
				.. M.inline(ev.data)
		)
	end
	return {
		message = table.concat(parts),
		heard = M.heard(events),
	}
end

-- Leading-prefix JSON scanner for truncated objects: extracts the value of
-- top-level field `name` only when it is complete (followed by `,` or `}`).
local function skip_ws(s: string, pos: number): number
	local _, stop = string.find(s, "^[ \t\n\r]*", pos)
	return (stop or (pos - 1)) + 1
end

local function scan_string(s: string, pos: number): (string?, number?)
	if string.sub(s, pos, pos) ~= '"' then
		return nil, nil
	end
	local i = pos + 1
	local n = #s
	while i <= n do
		local ch = string.sub(s, i, i)
		if ch == "\\" then
			i += 2
		elseif ch == '"' then
			local raw = string.sub(s, pos, i)
			local ok, decoded = pcall(json.decode, raw)
			if not ok or type(decoded) ~= "string" then
				return nil, nil
			end
			return decoded, i + 1
		else
			i += 1
		end
	end
	return nil, nil
end

local function scan_value(s: string, pos: number): (any, number?, boolean)
	pos = skip_ws(s, pos)
	if pos > #s then
		return nil, nil, false
	end
	local ch = string.sub(s, pos, pos)
	if ch == '"' then
		local str, next_pos = scan_string(s, pos)
		if next_pos == nil then
			return nil, nil, false
		end
		return str, next_pos, true
	elseif ch == "{" or ch == "[" then
		local depth = 0
		local in_str = false
		local i = pos
		local n = #s
		while i <= n do
			local c = string.sub(s, i, i)
			if in_str then
				if c == "\\" then
					i += 2
					continue
				elseif c == '"' then
					in_str = false
				end
			else
				if c == '"' then
					in_str = true
				elseif c == "{" or c == "[" then
					depth += 1
				elseif c == "}" or c == "]" then
					depth -= 1
					if depth == 0 then
						local ok, decoded = pcall(json.decode, string.sub(s, pos, i))
						if not ok then
							return nil, nil, false
						end
						return decoded, i + 1, true
					end
				end
			end
			i += 1
		end
		return nil, nil, false
	else
		local stop = string.find(s, "[,}%] \t\n\r]", pos)
		if stop == nil then
			return nil, nil, false
		end
		local raw = string.sub(s, pos, stop - 1)
		local ok, decoded = pcall(json.decode, raw)
		if not ok then
			return nil, nil, false
		end
		return decoded, stop, true
	end
end

local function leading(text: string, name: string): any
	local pos = skip_ws(text, 1)
	if string.sub(text, pos, pos) ~= "{" then
		return nil
	end
	pos += 1
	while true do
		pos = skip_ws(text, pos)
		local key, after_key = scan_string(text, pos)
		if key == nil or after_key == nil then
			return nil
		end
		pos = skip_ws(text, after_key)
		if string.sub(text, pos, pos) ~= ":" then
			return nil
		end
		local val, after_val, ok = scan_value(text, pos + 1)
		if not ok or after_val == nil then
			return nil
		end
		pos = skip_ws(text, after_val)
		local sep = string.sub(text, pos, pos)
		-- Only accept a value when the object continues past it with `,` or `}`.
		if sep ~= "," and sep ~= "}" then
			return nil
		end
		if key == name then
			return val
		end
		if sep ~= "," then
			return nil
		end
		pos += 1
	end
end

local function as_nonneg_int(v: any): number?
	if type(v) == "number" and v >= 0 and math.floor(v) == v then
		return v
	end
	return nil
end

local function split_lines(text: string): { string }
	local lines = {}
	local pos = 1
	local n = #text
	if n == 0 then
		return lines
	end
	while pos <= n do
		local nl = string.find(text, "\n", pos, true)
		if nl == nil then
			local line = string.sub(text, pos)
			if string.sub(line, -1) == "\r" then
				line = string.sub(line, 1, -2)
			end
			table.insert(lines, line)
			break
		else
			local line = string.sub(text, pos, nl - 1)
			if string.sub(line, -1) == "\r" then
				line = string.sub(line, 1, -2)
			end
			table.insert(lines, line)
			pos = nl + 1
		end
	end
	return lines
end

local function split_sep(text: string, sep: string): { string }
	local out = {}
	local pos = 1
	while true do
		local found = string.find(text, sep, pos, true)
		if found == nil then
			table.insert(out, string.sub(text, pos))
			break
		end
		table.insert(out, string.sub(text, pos, found - 1))
		pos = found + #sep
	end
	return out
end

-- Computes `{ next_hops, max_hops }` for an agent message sent in a turn that
-- heard `input`.
function M.hops_of(input: string): { [string]: any }
	local lines = split_lines(input)
	if #lines == 0 then
		return { next_hops = 1, max_hops = M.MAX_HOPS }
	end
	local header = lines[1]
	local prefix = "[events · "
	if string.sub(header, 1, #prefix) ~= prefix or string.sub(header, -1) ~= "]" then
		return { next_hops = 1, max_hops = M.MAX_HOPS }
	end
	local inner = string.sub(header, #prefix + 1, -2)
	local sep = string.find(inner, " · ", 1, true)
	if sep == nil then
		return { next_hops = 1, max_hops = M.MAX_HOPS }
	end
	local count_str = string.sub(inner, 1, sep - 1)
	if not string.match(count_str, "^[0-9]+$") then
		return { next_hops = 1, max_hops = M.MAX_HOPS }
	end
	local count = tonumber(count_str)
	if count == nil or count == 0 then
		return { next_hops = 1, max_hops = M.MAX_HOPS }
	end

	local events = {}
	local i = 2
	while i <= #lines do
		local line = lines[i]
		if string.sub(line, 1, 2) ~= "- " then
			return { next_hops = 1, max_hops = M.MAX_HOPS }
		end
		local fields = split_sep(string.sub(line, 3), " · ")
		if #fields ~= 4 or not VALID_KINDS[fields[2]] then
			return { next_hops = 1, max_hops = M.MAX_HOPS }
		end
		local data_line = lines[i + 1]
		if data_line == nil or string.sub(data_line, 1, 2) ~= "  " then
			return { next_hops = 1, max_hops = M.MAX_HOPS }
		end
		table.insert(events, { kind = fields[2], data = string.sub(data_line, 3) })
		i += 2
	end
	if #events ~= count then
		return { next_hops = 1, max_hops = M.MAX_HOPS }
	end
	for _, ev in ipairs(events) do
		if ev.kind ~= "message" then
			return { next_hops = 1, max_hops = M.MAX_HOPS }
		end
	end

	local furthest = 0
	for _, ev in ipairs(events) do
		local hops = as_nonneg_int(leading(ev.data, "hops"))
		if hops == nil then
			local head = leading(ev.data, "head")
			if type(head) == "string" then
				hops = as_nonneg_int(leading(head, "hops"))
			end
		end
		local effective = if hops ~= nil then hops else M.MAX_HOPS
		if effective > furthest then
			furthest = effective
		end
	end
	return { next_hops = furthest + 1, max_hops = M.MAX_HOPS }
end

return M
