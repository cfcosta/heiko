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
	local summary = heiko.text.test_summary(call.text)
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
