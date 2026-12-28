--!strict
-- Shared test fixtures and mock helpers for `plugins/heiko-memory/tests/`.
-- Pure Luau with no top-level `heiko.test` access so non-test plugin loaders
-- can also load `src/` cleanly.
local memory = require("./memory")

export type ModelFixture = {
	id: string,
	family: string,
	efforts: { string },
}

export type CompressRequest = {
	task: string,
}

local M = {}

M.SOL_MODEL = { id = "gpt-6.2-sol", family = "sol", efforts = { "low", "medium", "high" } }
M.LUNA_MODEL = { id = "gpt-6-luna", family = "luna", efforts = { "low", "medium", "high" } }
M.MODELS = { M.SOL_MODEL, M.LUNA_MODEL }
M.LUNA_MODELS = { M.LUNA_MODEL }

function M.contains(s: unknown, part: string): boolean
	return type(s) == "string" and string.find(s, part, 1, true) ~= nil
end

function M.compress_range(req: CompressRequest, fallback: string?): string
	return string.match(req.task, "Compress memories (#[%d%-]+)") or fallback or "?"
end

-- Builds a mock `infer_all` function that summarizes each `Compress memories`
-- request using `format_or_prefix` (either a string prefix or `function(range)`).
function M.range_infer_all(
	format_or_prefix: string | ((range: string) -> string),
	fallback: string?
): (reqs: { CompressRequest }) -> { { ok: boolean, value: string } }
	local formatter: (string) -> string = if type(format_or_prefix) == "function"
		then format_or_prefix :: (string) -> string
		else function(range: string): string
			return `{format_or_prefix}{range}`
		end
	return function(reqs: { CompressRequest }): { { ok: boolean, value: string } }
		local out: { { ok: boolean, value: string } } = {}
		for i, req in reqs do
			local range = M.compress_range(req, fallback)
			out[i] = { ok = true, value = formatter(range) }
		end
		return out
	end
end

-- Runs `fn(scopes.owner, scopes.user, scopes)` inside a `t.run(spec)` call.
function M.with_scope(t: any, fn: (owner: any, user: any, scopes: any) -> any, spec: { [string]: any }?, owner_id: string?): any
	local pid = owner_id or (if spec ~= nil then spec.owner else nil) or "test"
	local run = t.run(spec or {})
	return run:call(function()
		local scopes = memory.scopes({
			owner = { id = pid, name = pid },
			run = { checkout = if spec then spec.checkout else nil },
		})
		return fn(scopes.owner, scopes.user, scopes)
	end)
end

return M
