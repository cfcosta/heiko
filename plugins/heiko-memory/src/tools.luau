--!strict
-- Tool declarations, step formatters, and explicit-request handlers for heiko-memory.

local heiko = require("@heiko")
local context = require("./context")
local memory = require("./memory")
local render = require("./render")
local tree = require("./tree")
local ui_notes = require("./ui_notes")

local schema = heiko.schema
local ui: any = heiko.ui
local now_ms = heiko.now_ms
local without_nulls = heiko.values.strip_nulls
local USER: string = memory.USER

export type MemoryEnv = {
	settings: { [string]: any },
	run: memory.Run?,
	owner: {
		id: string,
		name: string?,
	}?,
	models: { any }?,
	now: any,
}

export type DistillRequest = {
	has_person: boolean,
	saved: { ui_notes.Saved },
	by: string,
}

type StepInput = {
	call: { [string]: any },
	result: { [string]: any }?,
}

local M = {}

-- Only `ceo` keeps the preferences that the whole team reads.
function M.keeps_shared(env: MemoryEnv): boolean
	return env.owner ~= nil and env.owner.name == "ceo"
end

local function need_string(args: { [string]: any }, key: string): string
	local value = args[key]
	if type(value) ~= "string" then
		error(`missing field \`{key}\``, 0)
	end
	return value
end

local function parse_supersedes(raw: unknown, want_user_scope: boolean): number?
	if raw == nil then
		return nil
	end
	if type(raw) == "number" then
		if raw < 0 or raw ~= math.floor(raw) then
			error("`supersedes` must be a non-negative integer memory id", 0)
		end
		return raw
	end
	if type(raw) ~= "string" then
		error("`supersedes` must be a memory id such as `12` or `#12`", 0)
	end
	local s: string = tree.strip_hash(heiko.text.trim(raw))
	if s == "" then
		return nil
	end
	if heiko.text.starts_with(s, USER) then
		if not want_user_scope then
			error(`cannot supersede \`{USER}\` memory from owner scope; pass \`scope = "user"\``, 0)
		end
		s = string.sub(s, #USER + 1)
	end
	local id = string.match(s, "^(%d+)$")
	if id == nil then
		error(string.format("%q is not a single memory id to supersede (pass an integer id like `12`)", tostring(raw)), 0)
	end
	return tonumber(id)
end

local function tool(
	call: (args: { [string]: any }, env: MemoryEnv) -> (string, { [string]: any })
): (args: { [string]: any }?, _model: any, env: MemoryEnv) -> any
	return function(args: { [string]: any }?, _model: any, env: MemoryEnv): any
		local answer, details = call(without_nulls(args or {}), env)
		return heiko.reply(answer, details)
	end
end

local function writable(env: MemoryEnv, id: string, requested: unknown, request: DistillRequest?): (memory.Scope, string)
	local scopes = memory.scopes(env)
	local scope, target, err = memory.resolve(scopes, id, requested)
	if scope == nil or target == nil then
		error(err, 0)
	end
	if scope == scopes.user then
		if not M.keeps_shared(env) or (request ~= nil and not request.has_person) then
			error("Shared preferences are read-only here. Use owner scope for workspace notes.", 0)
		end
	end
	return scope, target
end

local function note_call(args: { [string]: any }, env: MemoryEnv, request: DistillRequest?): (string, { [string]: any })
	local text = need_string(args, "text")
	local scope = writable(env, "", args.scope, request)
	local supersedes = parse_supersedes(args.supersedes, scope.prefix == USER)
	local at_ms: number = now_ms(env)
	local date_str: string = memory.date_of(env, at_ms)
	local by = if request ~= nil then request.by else "agent"
	local written, why = scope:note({
		text = text,
		detail = args.detail,
		files = args.files,
		supersedes = supersedes,
		source = {
			by = by,
			run = if env.run ~= nil then env.run.id else nil,
			model = if env.run ~= nil then env.run.model else nil,
		},
	}, at_ms, date_str)
	if written == nil then
		error(why, 0)
	end
	local headline = if written.redacted == 0 then written.text else nil
	if request ~= nil then
		table.insert(request.saved, { id = written.qualified_id, text = headline })
	end
	return render.render_noted(written),
		{
			id = written.qualified_id,
			prefix = written.prefix,
			text = headline,
			detail = if written.redacted == 0 then written.detail else nil,
			files = written.files,
			supersedes = written.supersedes,
			redacted = written.redacted,
		}
end

local function zoom_call(args: { [string]: any }, env: MemoryEnv): (string, { [string]: any })
	local raw_id = need_string(args, "id")
	local scope, target, err = memory.resolve(memory.scopes(env), raw_id, args.scope)
	if scope == nil then
		error(err, 0)
	end
	local zoomed, zoom_err = scope:zoom(target)
	if zoomed == nil then
		error(zoom_err, 0)
	end
	return zoomed.text,
		{
			id = zoomed.id,
			kind = zoomed.kind,
			text = zoomed.text,
		}
end

local function recall_call(args: { [string]: any }, env: MemoryEnv): (string, { [string]: any })
	local query = need_string(args, "query")
	local page = memory.recall(memory.scopes(env), query, {
		regex = args.regex,
		limit = args.limit,
		scope = args.scope,
	})
	local ids: { string } = array({})
	local texts: { string } = array({})
	for _, hit in page.hits do
		table.insert(ids, `#{hit.id}`)
		table.insert(texts, `#{hit.id} {hit.entry.text}`)
	end
	return render.render_hits(page),
		{
			ids = ids,
			texts = texts,
			total = page.total,
			has_more = page.total > #page.hits,
			regex = args.regex == true,
		}
end

local function forget_call(args: { [string]: any }, env: MemoryEnv): (string, { [string]: any })
	local raw_id = need_string(args, "id")
	local scope, target = writable(env, raw_id, args.scope, nil)
	local dropped, forget_err = scope:forget(target)
	if dropped == nil then
		error(forget_err, 0)
	end
	local names: { string } = array({})
	for _, b in dropped do
		table.insert(names, `#{scope.prefix}{tree.format_id(b[1], b[2])}`)
	end
	local first = names[1] or `#{scope.prefix}{target}`
	return string.format(
		"Dropped %s (%s); raw memories remain intact and will re-compress in the background.",
		heiko.count.plural(#names, "summary block", "summary blocks"),
		table.concat(names, ", ")
	),
		{
			id = string.sub(first, 2),
			dropped = #names,
			blocks = names,
		}
end

local function lines_of(text: string?): number
	local _, breaks = string.gsub(text or "", "\n", "")
	return breaks + 1
end

local steps = {}

function steps.memory_note(input: StepInput): { [string]: any }
	local written: { [string]: any } = input.result or {}
	local id_stamp = `#{tostring(written.id or "?")}`
	if written.supersedes ~= nil then
		id_stamp ..= ` · supersedes #{tostring(written.prefix or "")}{tostring(written.supersedes)}`
	end
	if (written.redacted or 0) > 0 then
		return {
			subject = `#{tostring(written.id or "?")}`,
			receipt = { ui.receipt.stamp(`{id_stamp} · redacted`, "warn") },
		}
	end
	return {
		subject = written.text or `#{tostring(written.id or "?")}`,
		receipt = { ui.receipt.stamp(id_stamp) },
		body = if written.detail then ui.form.code("markdown", written.detail) else nil,
	}
end

function steps.memory_zoom(input: StepInput): { [string]: any }
	local zoomed: { [string]: any } = input.result or {}
	local text: string = zoomed.text or ""
	return {
		subject = `#{tostring(zoomed.id or input.call.id or "?")}`,
		receipt = { ui.receipt.count(lines_of(text), "line") },
		body = ui.form.code("markdown", text),
	}
end

function steps.memory_recall(input: StepInput): { [string]: any }
	local found: { [string]: any } = input.result or {}
	local texts: { string } = found.texts or {}
	return {
		subject = input.call.query,
		receipt = { ui.receipt.count(#texts, "memory") },
		body = if #texts > 0 then ui.form.names(texts, "memory") else nil,
	}
end

function steps.memory_forget(input: StepInput): { [string]: any }
	local res: { [string]: any } = input.result or {}
	local blocks: { string } = res.blocks or {}
	return {
		subject = `#{tostring(res.id or input.call.id or "?")}`,
		receipt = { ui.receipt.count(res.dropped or #blocks, "block") },
		body = if #blocks > 0 then ui.form.names(blocks, "block") else nil,
	}
end

local NOTE_DESCRIPTION = "Append one durable, non-obvious finding to chronological memory for future runs: an architectural decision and why, a hidden repository invariant, a non-default build/test command, a gotcha (symptom, cause, fix, and failed attempts not to repeat), or a lasting preference the user explicitly asked to keep. Keep `text` to one dense line (at most 280 UTF-8 bytes) so it fits the wake timeline; put exact commands, flags, versions, error strings, or multi-step details in `detail`, and tracked repository paths in `files`. If this finding replaces an outdated memory `#k`, pass `supersedes = k`. Never record task progress, TODOs, plans, git history, or facts trivially visible from `ls` or manifest files."

local NOTE_PARAMETERS = schema.object({
	text = schema.string("One-line durable claim (at most 280 UTF-8 bytes, no line breaks)"),
	detail = schema.string("Optional full prose Markdown (exact commands, flags, versions, error strings, or attempts) shown when zoomed"),
	files = schema.array(
		schema.string(),
		"Paths in the current checkout that this note depends on. Edits or commits in that repository flag it as potentially stale. Omit when no checkout is open."
	),
	supersedes = {
		type = { "integer", "string" },
		description = "Optional existing memory id (such as 12 or \"#12\" or \"user:3\") that this newer finding replaces",
	},
	scope = schema.string("owner for this workspace (default) or user for lasting shared preferences (writable by the lead agent)"),
}, { "text" })

M.declarations = {
	memory_context = {
		audience = "agent",
		kind = "change",
		description = "Read a named agent's private memory/context.md with {}. New sessions load these facts and resumed sessions receive changes. To replace them, pass previous (the exact text you read) and text (up to 4096 UTF-8 bytes, empty to clear). Keep unrelated facts. Use memory_note for chronological findings.",
		parameters = schema.object({
			previous = schema.string(),
			text = schema.string(),
		}, nil, { closed = true }),
		output_schema = schema.object({
			text = schema.string(),
			redacted = schema.integer(),
		}, { "text" }),
		call = tool(context.call),
	},
	memory_note = {
		kind = "change",
		description = NOTE_DESCRIPTION,
		parameters = NOTE_PARAMETERS,
		call = tool(function(args: { [string]: any }, env: MemoryEnv): (string, { [string]: any })
			return note_call(args, env, nil)
		end),
		subject = "text",
		step = steps.memory_note,
	},
	memory_zoom = {
		kind = "look",
		description = "Drill one level deeper into a summary block (`\"16-31\"` -> its two child halves `#16-23` and `#24-31`, down to raw memory lines) or open a single memory (`\"42\"` or `\"user:3\"`) to read its full Markdown `detail`, provenance, supersession links, staleness notice, and tracked files.",
		parameters = schema.object({
			id = schema.string("Block range (like \"16-31\" or \"#16-31\") or single memory id (like \"42\" or \"user:3\") copied from wake or recall"),
			scope = schema.string("Optional scope: owner (default) or user (inferred automatically when `id` starts with `user:`)"),
		}, { "id" }),
		call = tool(zoom_call),
		subject = "id",
		step = steps.memory_zoom,
	},
	memory_recall = {
		kind = "search",
		description = "Search every raw memory headline, detail, and tracked file path across this workspace and user preferences (BM25 full-text search by default, or case-insensitive regular expression when `regex` is true). Use this whenever looking for a specific identifier, flag, path, or error string that may be compressed inside an older `#a-b` wake block.",
		parameters = schema.object({
			query = schema.string("Words, identifiers, paths, error text, or regular expression (when `regex` is true) to search for"),
			regex = schema.boolean("When true, match `query` as a case-insensitive regular expression across all raw memories"),
			limit = schema.integer("Maximum matches to return (default 12, at most 50)", { minimum = 1, maximum = 50 }),
			scope = schema.string("Optional filter: owner or user (searches both by default)"),
		}, { "query" }),
		call = tool(recall_call),
		subject = "query",
		step = steps.memory_recall,
	},
	memory_forget = {
		kind = "change",
		description = "Invalidate a compressed summary block (`\"16-31\"` or `\"user:0-7\"`) and any larger ancestor summaries built from it when zooming reveals the summary dropped an important detail. Raw memories are never deleted; background compression rebuilds the dropped summaries cleanly.",
		parameters = schema.object({
			id = schema.string("Aligned power-of-two block range (such as \"16-31\" or \"user:0-7\") to rebuild"),
			scope = schema.string("Optional scope: owner (default) or user (writable by the lead agent)"),
		}, { "id" }),
		call = tool(forget_call),
		subject = "id",
		step = steps.memory_forget,
	},
}

-- Tool set for plugin-owned distillation: binds `request` explicitly with no
-- coroutine-keyed global state.
function M.distill_tools(request: DistillRequest): { any }
	return {
		"memory_recall",
		"memory_zoom",
		{
			name = "memory_note",
			description = NOTE_DESCRIPTION,
			parameters = NOTE_PARAMETERS,
			call = tool(function(args: { [string]: any }, env: MemoryEnv): (string, { [string]: any })
				return note_call(args, env, request)
			end),
		},
	}
end

return M
