-- Language-neutral test summary parser for command output.
-- Supports nextest, cargo test, pytest, vitest/jest, and go test.
local M = {}

-- Strip ANSI SGR escape sequences so colored summaries parse uniformly.
function M.strip_ansi(s)
	return (string.gsub(s, "\27%[[0-9;]*[A-Za-z]", ""))
end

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

-- Parse the last recognizable test summary from `text`, or nil.
function M.parse(text)
	if type(text) ~= "string" or text == "" then
		return nil
	end
	local clean = M.strip_ansi(text)
	local lines = {}
	for line in string.gmatch(clean .. "\n", "(.-)\r?\n") do
		table.insert(lines, line)
	end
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

return M
