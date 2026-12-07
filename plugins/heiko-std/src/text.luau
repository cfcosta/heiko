-- `heiko.text`: text by its characters. Text is UTF-8, as everything a
-- plugin is given is.

return function(heiko)
local text = {}
heiko.text = text

-- Whether the code point `code` is white space, as Unicode has it
-- (`White_Space`): what Rust's `char::is_whitespace` says.
text.is_space = unicode.is_space

local is_space = text.is_space

-- `s` without the white space it starts and ends with (invalid-UTF-8 safe:
-- falls back to ASCII white space if `s` is not valid UTF-8).
function text.trim(s)
	if utf8.len(s) == nil then
		return (string.match(s, "^%s*(.-)%s*$"))
	end
	local first, last = nil, 0
	for at, code in utf8.codes(s) do
		if not is_space(code) then
			first = first or at
			last = utf8.offset(s, 2, at) - 1
		end
	end
	if first == nil then
		return ""
	end
	return string.sub(s, first, last)
end

-- `s` on one line: each run of white space one space, none at its ends
-- (invalid-UTF-8 safe: falls back to ASCII white space if `s` is not valid UTF-8).
function text.one_line(s)
	if utf8.len(s) == nil then
		return (string.gsub(string.match(s, "^%s*(.-)%s*$"), "%s+", " "))
	end
	local words, from = {}, nil
	for at, code in utf8.codes(s) do
		if is_space(code) then
			if from ~= nil then
				table.insert(words, string.sub(s, from, at - 1))
				from = nil
			end
		elseif from == nil then
			from = at
		end
	end
	if from ~= nil then
		table.insert(words, string.sub(s, from))
	end
	return table.concat(words, " ")
end

-- The first `chars` characters of `s`, and whether it has more
-- (invalid-UTF-8 safe: falls back to byte slicing if `s` is not valid UTF-8).
function text.prefix(s, chars)
	if chars < 1 then
		return "", s ~= ""
	end
	if utf8.len(s) == nil then
		if #s <= chars then
			return s, false
		end
		return string.sub(s, 1, chars), true
	end
	local after = utf8.offset(s, chars + 1)
	if after == nil or after > #s then
		return s, false
	end
	return string.sub(s, 1, after - 1), true
end

-- `s` in at most `chars` characters: whole when it fits, else cut with
-- an ellipsis as its last character.
function text.cut(s, chars)
	local _, more = text.prefix(s, chars)
	if not more then
		return s
	end
	if chars < 1 then
		return ""
	end
	return text.prefix(s, chars - 1) .. "…"
end

-- The characters of `s`, as code points, in order.
function text.codes(s)
	local out = array({})
	for _, code in utf8.codes(s) do
		table.insert(out, code)
	end
	return out
end

-- Truncates `s` to at most `max_bytes` UTF-8 bytes without splitting a
-- multi-byte code point. Returns `(truncated, was_cut)`.
function text.cut_bytes(s, max_bytes)
	if max_bytes < 1 then
		return "", #s > 0
	end
	if #s <= max_bytes then
		return s, false
	end
	local cut = max_bytes
	-- Walk back while the next byte (`cut + 1`) is a UTF-8 continuation byte
	-- (`10xxxxxx`, 0x80..0xBF), so we stop cleanly between code points.
	while cut > 0 do
		local next_byte = string.byte(s, cut + 1)
		if next_byte == nil or next_byte < 0x80 or next_byte >= 0xC0 then
			break
		end
		cut -= 1
	end
	return string.sub(s, 1, cut), true
end

-- The last `chars` characters of `s` (invalid-UTF-8 safe: falls back to byte
-- slicing only if `s` is not valid UTF-8).
function text.tail(s, chars)
	if chars < 1 then
		return ""
	end
	local count = utf8.len(s)
	if count == nil then
		if #s <= chars then
			return s
		end
		return string.sub(s, #s - chars + 1)
	end
	if count <= chars then
		return s
	end
	local start = utf8.offset(s, count - chars + 1)
	if start == nil then
		return s
	end
	return string.sub(s, start)
end

-- Clips `s` to `head` leading characters and `tail` trailing characters,
-- joined by `" … "` when shortened (omitting `" … "` on either side if
-- `head == 0` or `tail == 0`). Invalid-UTF-8 safe.
function text.clip(s, head, tail)
	head = head or 0
	tail = tail or 0
	local count = utf8.len(s)
	if count == nil then
		if #s <= head + tail then
			return s
		end
		if head <= 0 then
			return "…" .. string.sub(s, #s - tail + 1)
		elseif tail <= 0 then
			return string.sub(s, 1, head) .. "…"
		end
		return string.sub(s, 1, head) .. " … " .. string.sub(s, #s - tail + 1)
	end
	if count <= head + tail then
		return s
	end
	if head <= 0 then
		if tail <= 0 then
			return ""
		end
		return "…" .. text.tail(s, tail)
	elseif tail <= 0 then
		return (text.prefix(s, head)) .. "…"
	end
	return (text.prefix(s, head)) .. " … " .. text.tail(s, tail)
end

-- Splits `s` into lines (stripping `\r` from `\r\n`), returning an array.
-- Empty string yields `{}`; a single trailing `\n` does not invent an extra
-- empty line.
function text.lines(s)
	local out = array({})
	if s == "" then
		return out
	end
	local pos = 1
	local n = #s
	while pos <= n do
		local nl = string.find(s, "\n", pos, true)
		if nl == nil then
			local line = string.sub(s, pos)
			if string.sub(line, -1) == "\r" then
				line = string.sub(line, 1, -2)
			end
			table.insert(out, line)
			break
		end
		local line = string.sub(s, pos, nl - 1)
		if string.sub(line, -1) == "\r" then
			line = string.sub(line, 1, -2)
		end
		table.insert(out, line)
		pos = nl + 1
	end
	return out
end

-- Escapes markdown metacharacters so user or model strings can be interpolated
-- safely inside `ui.rich` spans (e.g., `"**" .. text.escape_rich(s) .. "**"`).
function text.escape_rich(s)
	return (string.gsub(tostring(s or ""), "([\\*_%[%]`~])", "\\%1"))
end

-- Whether `s` begins with plain `prefix`.
function text.starts_with(s, prefix)
	if type(s) ~= "string" or type(prefix) ~= "string" then
		return false
	end
	return prefix == "" or string.sub(s, 1, #prefix) == prefix
end

-- Whether `s` ends with plain `suffix`.
function text.ends_with(s, suffix)
	if type(s) ~= "string" or type(suffix) ~= "string" then
		return false
	end
	if suffix == "" then
		return true
	end
	return #s >= #suffix and string.sub(s, -#suffix) == suffix
end

-- `s` without leading Unicode white space (falls back to ASCII on invalid UTF-8).
function text.trim_start(s)
	if utf8.len(s) == nil then
		return (string.gsub(s, "^%s+", ""))
	end
	for at, code in utf8.codes(s) do
		if not is_space(code) then
			return string.sub(s, at)
		end
	end
	return ""
end

-- `s` without trailing Unicode white space (falls back to ASCII on invalid UTF-8).
function text.trim_end(s)
	if utf8.len(s) == nil then
		return (string.gsub(s, "%s+$", ""))
	end
	local last = 0
	for at, code in utf8.codes(s) do
		if not is_space(code) then
			last = utf8.offset(s, 2, at) - 1
		end
	end
	if last == 0 then
		return ""
	end
	return string.sub(s, 1, last)
end

-- Whether `s` is nil, `json.null`, empty, or contains only Unicode white space.
function text.blank(s)
	if s == nil or s == json.null then
		return true
	end
	return text.trim(s) == ""
end

-- The first line of `s`, with any trailing `\r` removed (`""` when empty or nil).
function text.first_line(s)
	if type(s) ~= "string" or s == "" then
		return ""
	end
	return string.match(s, "^([^\r\n]*)") or ""
end

-- Removes ANSI CSI escape sequences (such as SGR color codes) from `s`.
function text.strip_ansi(s)
	if type(s) ~= "string" then
		return ""
	end
	return (string.gsub(s, "\27%[[0-9;?]*[A-Za-z]", ""))
end

-- Joins `items` in English: `""`, `"a"`, `"a and b"`, `"a, b and c"`.
function text.list(items)
	if type(items) ~= "table" or #items == 0 then
		return ""
	end
	if #items == 1 then
		return tostring(items[1])
	end
	local head = {}
	for i = 1, #items - 1 do
		table.insert(head, tostring(items[i]))
	end
	return table.concat(head, ", ") .. " and " .. tostring(items[#items])
end

end
