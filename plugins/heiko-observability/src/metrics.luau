-- Pure metrics, formatting, and verification classification helpers for
-- `heiko-observability`.
local heiko = require("heiko")

local M = {}

local MAX_COMMAND_CHARS = 60

-- Formats a millisecond duration concisely: `45ms`, `1.2s`, `2m 05s`.
function M.format_ms(ms)
	if type(ms) ~= "number" or ms < 0 then
		return "—"
	end
	ms = math.floor(ms + 0.5)
	if ms < 1000 then
		return tostring(ms) .. "ms"
	end
	local tenths = math.floor((ms + 50) / 100)
	if tenths < 600 then
		return string.format("%d.%ds", tenths // 10, tenths % 10)
	end
	local whole = math.floor((ms + 500) / 1000)
	local mins = whole // 60
	local rem = whole % 60
	return string.format("%dm %02ds", mins, rem)
end

-- Rounded integer cache hit percentage across prompt-side tokens, matching
-- `heiko-agent`'s meter formula: `cache_read / (input + cache_read + cache_write)`.
-- Returns `nil` when prompt tokens are zero so callers never display NaN or a
-- misleading `0%`.
function M.cache_hit_ratio(usage)
	if type(usage) ~= "table" then
		return nil
	end
	local input = tonumber(usage.input) or 0
	local cache_read = tonumber(usage.cache_read) or 0
	local cache_write = tonumber(usage.cache_write) or 0
	local prompt_in = input + cache_read + cache_write
	if prompt_in <= 0 then
		return nil
	end
	return math.floor((cache_read * 100 + prompt_in / 2) / prompt_in)
end

-- Total token count across input, output, cache_read, and cache_write.
function M.total_tokens(usage)
	if type(usage) ~= "table" then
		return 0
	end
	return (tonumber(usage.input) or 0)
		+ (tonumber(usage.output) or 0)
		+ (tonumber(usage.cache_read) or 0)
		+ (tonumber(usage.cache_write) or 0)
end

-- Language-neutral test summary parsers for command output.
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

-- Returns `{ passed = n, total = m }` for recognizable test output, or `nil`.
function M.parse_test_summary(text)
	if type(text) ~= "string" or text == "" then
		return nil
	end
	local clean = heiko.text.strip_ansi(text)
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

-- Patterns identifying shell commands that perform tests, lints, typechecks,
-- or build verification. Language-neutral across Rust, Python, JS/TS, Go,
-- Make, and Nix.
local VERIFY_PATTERNS = {
	"%f[%w_]nextest%f[^%w_]",
	"%f[%w_]pytest%f[^%w_]",
	"%f[%w_]vitest%f[^%w_]",
	"%f[%w_]jest%f[^%w_]",
	"%f[%w_]clippy%f[^%w_]",
	"%f[%w_]ruff%f[^%w_]",
	"%f[%w_]mypy%f[^%w_]",
	"%f[%w_]pyright%f[^%w_]",
	"%f[%w_]eslint%f[^%w_]",
	"%f[%w_]biome%f[^%w_]",
	"%f[%w_]tsc%f[^%w_]",
	"%f[%w_]typecheck%f[^%w_]",
	"%f[%w_]cargo%s+test%f[^%w_]",
	"%f[%w_]cargo%s+check%f[^%w_]",
	"%f[%w_]cargo%s+fmt%s+.*%-%-check",
	"%f[%w_]go%s+test%f[^%w_]",
	"%f[%w_]go%s+vet%f[^%w_]",
	"%f[%w_]npm%s+test%f[^%w_]",
	"%f[%w_]npm%s+run%s+test%f[^%w_]",
	"%f[%w_]npm%s+run%s+lint%f[^%w_]",
	"%f[%w_]npm%s+run%s+check%f[^%w_]",
	"%f[%w_]pnpm%s+test%f[^%w_]",
	"%f[%w_]bun%s+test%f[^%w_]",
	"%f[%w_]make%s+test%f[^%w_]",
	"%f[%w_]make%s+check%f[^%w_]",
	"%f[%w_]nix%s+flake%s+check%f[^%w_]",
}

-- Whether a shell command string looks like a verification/test/check step.
function M.is_verify_command(cmd)
	if type(cmd) ~= "string" or cmd == "" then
		return false
	end
	local lowered = string.lower(cmd)
	for _, pat in ipairs(VERIFY_PATTERNS) do
		if string.match(lowered, pat) ~= nil then
			return true
		end
	end
	return false
end

-- Short, single-line display form of a shell command.
function M.short_command(cmd)
	if type(cmd) ~= "string" then
		return ""
	end
	local line = heiko.text.trim(heiko.text.first_line(cmd))
	return heiko.text.cut(line, MAX_COMMAND_CHARS)
end

-- Extracts the numeric exit code from an `exec_command` result payload, or nil.
function M.exit_code_of(call)
	if type(call) ~= "table" then
		return nil
	end
	if type(call.structured) == "table" and type(call.structured.exit_code) == "number" then
		return call.structured.exit_code
	end
	if type(call.details) == "table" and type(call.details.term) == "table" then
		if type(call.details.term.exitCode) == "number" then
			return call.details.term.exitCode
		end
	end
	return nil
end

-- Classifies an `after_tool_result` call as a verification outcome, or returns
-- `nil` if the call is not a completed verification/test/check command.
function M.classify_verification(call)
	if type(call) ~= "table" or call.name ~= "exec_command" then
		return nil
	end
	if type(call.structured) == "table" and call.structured.running == true then
		return nil
	end
	local cmd = type(call.args) == "table" and call.args.cmd or nil
	local summary = M.parse_test_summary(call.text)
	if summary == nil and not M.is_verify_command(cmd) then
		return nil
	end
	local exit_code = M.exit_code_of(call)
	local passed
	if summary ~= nil then
		passed = summary.passed == summary.total and (exit_code == nil or exit_code == 0) and call.ok ~= false
	elseif exit_code ~= nil then
		passed = exit_code == 0
	else
		passed = call.ok ~= false
	end
	return {
		status = passed and "pass" or "fail",
		command = M.short_command(cmd),
		exit_code = exit_code,
		passed = summary and summary.passed or nil,
		total = summary and summary.total or nil,
	}
end

-- Sorts per-tool stats deterministically: slowest total_ms first, then highest
-- call count, then alphabetical tool name.
function M.sorted_tools(by_name)
	local list = {}
	if type(by_name) ~= "table" then
		return list
	end
	for name, stat in pairs(by_name) do
		table.insert(list, {
			name = name,
			calls = stat.calls or 0,
			errors = stat.errors or 0,
			total_ms = stat.total_ms,
			max_ms = stat.max_ms,
		})
	end
	table.sort(list, function(a, b)
		local ams = a.total_ms or -1
		local bms = b.total_ms or -1
		if ams ~= bms then
			return ams > bms
		end
		if a.calls ~= b.calls then
			return a.calls > b.calls
		end
		return a.name < b.name
	end)
	return list
end

return M
