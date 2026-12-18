-- `heiko.tests`: what a test runner's output says of its tests. The
-- harness a package's own tests are written with is `heiko.test`, not
-- this.

return function(heiko)
local tests = {}
heiko.tests = tests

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
function tests.summary(s)
	if type(s) ~= "string" or s == "" then
		return nil
	end
	local clean = heiko.text.strip_ansi(s)
	local lines = heiko.text.lines(clean)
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

end
