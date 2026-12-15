-- Shared test fixtures and mock helpers for `plugins/heiko-memory/tests/`.
-- Pure Luau with no top-level `heiko.test` access so non-test plugin loaders
-- can also load `src/` cleanly.
local memory = require("memory")

local M = {}

M.SOL_MODEL = { id = "gpt-6.2-sol", family = "sol", efforts = { "low", "medium", "high" } }
M.LUNA_MODEL = { id = "gpt-6-luna", family = "luna", efforts = { "low", "medium", "high" } }
M.MODELS = { M.SOL_MODEL, M.LUNA_MODEL }
M.LUNA_MODELS = { M.LUNA_MODEL }

function M.contains(s, part)
	return type(s) == "string" and string.find(s, part, 1, true) ~= nil
end

function M.compress_range(req, fallback)
	return string.match(req.task, "Compress memories (#[%d%-]+)") or fallback or "?"
end

-- Builds a mock `infer_all` function that summarizes each `Compress memories`
-- request using `format_or_prefix` (either a string prefix or `function(range)`).
function M.range_infer_all(format_or_prefix, fallback)
	return function(reqs)
		local out = {}
		for i, req in ipairs(reqs) do
			local range = M.compress_range(req, fallback)
			local value = type(format_or_prefix) == "function" and format_or_prefix(range)
				or (format_or_prefix .. range)
			out[i] = { ok = true, value = value }
		end
		return out
	end
end

-- Runs `fn(scopes.project, scopes.user, scopes)` inside a `t.run(spec)` call.
function M.with_scope(t, fn, spec, project_id)
	local pid = project_id or (spec and spec.project) or "test"
	local run = t.run(spec or {})
	return run:call(function()
		local scopes = memory.scopes({ project = { id = pid, name = pid, repos = {} } })
		return fn(scopes.project, scopes.user, scopes)
	end)
end

return M
