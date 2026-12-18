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
	return unicode.trim(s)
end

-- `s` on one line: each run of white space one space, none at its ends
-- (invalid-UTF-8 safe: falls back to ASCII white space if `s` is not valid UTF-8).
function text.one_line(s)
	if utf8.len(s) == nil then
		return (string.gsub(string.match(s, "^%s*(.-)%s*$"), "%s+", " "))
	end
	return unicode.one_line(s)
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
	if (utf8.len(s) or #s) <= head + tail then
		return s
	end
	if head <= 0 then
		return tail <= 0 and "" or ("…" .. text.tail(s, tail))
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
	local pos, n = 1, #s
	while pos <= n do
		local nl = string.find(s, "\n", pos, true)
		local line = string.sub(s, pos, nl and (nl - 1) or n)
		if string.sub(line, -1) == "\r" then
			line = string.sub(line, 1, -2)
		end
		table.insert(out, line)
		if nl == nil then
			break
		end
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

-- The summary line each of several test runners ends its output with,
-- read as `{ passed, total }`; nil for a line that is none of them.
-- `12 tests run: 11 passed, 1 skipped`.
local function parse_nextest(line)
	local before, after = string.match(line, "^(.-)%s+tests run:%s+(.*)$")
	if before == nil then
		return nil
	end
	local total = tonumber(string.match(before, "(%d+)%s*$"))
	local passed = tonumber(string.match(after, "^(%d+)"))
	if total ~= nil and passed ~= nil then
		return { passed = passed, total = total }
	end
	return nil
end

-- `test result: ok. 18 passed; 0 failed;`.
local function parse_cargo_test(line)
	local passed, failed = string.match(line, "test result:%s+%a+%.%s+(%d+)%s+passed;%s+(%d+)%s+failed;")
	if passed ~= nil and failed ~= nil then
		local p = tonumber(passed)
		local f = tonumber(failed)
		return { passed = p, total = p + f }
	end
	return nil
end

local function parse_jest_or_vitest(line)
	-- Jest:   "Tests:       2 failed, 10 passed, 12 total"
	-- Vitest: "Tests  2 failed | 10 passed (12)" or "Tests  12 passed (12)"
	if not string.match(line, "^%s*Tests:?%s+") then
		return nil
	end
	local total = tonumber(string.match(line, "(%d+)%s+total"))
		or tonumber(string.match(line, "%((%d+)%)%s*$"))
	local passed = tonumber(string.match(line, "(%d+)%s+passed"))
	local failed = tonumber(string.match(line, "(%d+)%s+failed"))
	if total ~= nil and (passed ~= nil or failed ~= nil) then
		return { passed = passed or 0, total = total }
	end
	return nil
end

local function parse_pytest(line)
	-- Pytest summary line: "=== 10 passed, 2 failed in 1.23s ===" or "12 passed in 0.4s"
	if not string.match(line, "in%s+%d+%.?%d*s") then
		return nil
	end
	local passed = tonumber(string.match(line, "(%d+)%s+passed"))
	local failed = tonumber(string.match(line, "(%d+)%s+failed"))
	local errored = tonumber(string.match(line, "(%d+)%s+errors?"))
	if passed == nil and failed == nil and errored == nil then
		return nil
	end
	local p = passed or 0
	local f = (failed or 0) + (errored or 0)
	return { passed = p, total = p + f }
end

-- How many tests passed, of how many, as a command's output `s` says
-- in the summary of a known test runner: `{ passed = n, total = m }`,
-- or nil when it has none. Color codes are ignored, and the last summary
-- counts. Output with no summary line and `--- PASS:` / `--- FAIL:`
-- lines is counted by those.
function text.test_summary(s)
	if type(s) ~= "string" or s == "" then
		return nil
	end
	local clean = text.strip_ansi(s)
	local lines = text.lines(clean)
	for i = #lines, 1, -1 do
		local line = lines[i]
		local found = parse_nextest(line)
			or parse_cargo_test(line)
			or parse_jest_or_vitest(line)
			or parse_pytest(line)
		if found ~= nil then
			return found
		end
	end
	-- Go test verbose output: count `--- PASS:` and `--- FAIL:` lines.
	local go_pass, go_fail = 0, 0
	for _, line in ipairs(lines) do
		if string.match(line, "^%s*%-%-%-%s+PASS:%s+") then
			go_pass += 1
		elseif string.match(line, "^%s*%-%-%-%s+FAIL:%s+") then
			go_fail += 1
		end
	end
	if go_pass + go_fail > 0 then
		return { passed = go_pass, total = go_pass + go_fail }
	end
	return nil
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
