-- Shared test fixtures and mock helpers for `plugins/heiko-memory/tests/`.
-- Pure Luau with no top-level `heiko.test` access so non-test plugin loaders
-- can also load `src/` cleanly.
local memory = require("memory")
local read = require("import_read")

local M = {}

M.HOME = "/home/p"

M.ROOTS = {
	["~/.claude"] = M.HOME .. "/.claude",
	["~/.codex"] = M.HOME .. "/.codex",
	["~/.gemini/antigravity"] = M.HOME .. "/.gemini/antigravity",
	["~/.gemini/antigravity-cli"] = M.HOME .. "/.gemini/antigravity-cli",
}

M.SOL_MODEL = { id = "gpt-6.2-sol", family = "sol", efforts = { "low", "medium", "high" } }
M.LUNA_MODEL = { id = "gpt-6-luna", family = "luna", efforts = { "low", "medium", "high" } }
M.MODELS = { M.SOL_MODEL, M.LUNA_MODEL }
M.LUNA_MODELS = { M.LUNA_MODEL }

function M.contains(s, part)
	return type(s) == "string" and string.find(s, part, 1, true) ~= nil
end

function M.jsonl(events)
	local out = {}
	for _, event in ipairs(events) do
		table.insert(out, json.encode(event) .. "\n")
	end
	return table.concat(out)
end

-- Formats `value` as a YAML scalar that decodes back to the string `value`.
local function yaml_string(value, quoted)
	if not quoted then
		local ok, decoded = pcall(yaml.decode, value)
		if ok and decoded == value then
			return value
		end
	end
	return json.encode(value)
end

-- Builds a Claude Code memory note file with YAML front matter.
function M.claude_note(name, kind, body, opts)
	opts = opts or {}
	local description = opts.description or (name .. " summary")
	local nested = opts.nested ~= false
	local quoted = opts.quoted == true
	local typed = nested
			and ("metadata:\n  node_type: memory\n  type: " .. kind .. "\n  originSessionId: s-1\n")
		or ("type: " .. kind .. "\n")
	return "---\nname: "
		.. yaml_string(name, quoted)
		.. "\ndescription: "
		.. yaml_string(description, quoted)
		.. "\n"
		.. typed
		.. "---\n\n"
		.. body
		.. "\n"
end

function M.claude_memory_path(folder, name, home)
	return (home or M.HOME) .. "/.claude/projects/" .. read.encode(folder) .. "/memory/" .. name .. ".md"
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
