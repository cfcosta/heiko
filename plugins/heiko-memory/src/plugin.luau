--!strict
-- heiko-memory: SQLite-backed hierarchical chronological memory (OptMem).
--
-- Architecture:
-- - Chronological log (`log:<id>`) + power-of-two binary summary tree
--   (`tree:<size>:<k>`) stored in `heiko.store` (per project) and
--   `heiko.store.app` (cross-project user preferences + external agent imports).
-- - Zero-turn `start` wake: injects the age-decayed hierarchical cover of
--   `project` and `user` memories directly into Turn 1 context (with prompt-cache
--   deduplication across subsequent turns of the same chat), never failing or
--   blocking when tail blocks are still merging.
-- - Background parallel `nap` job (`jobs.memory`): compresses pending blocks
--   asynchronously via `heiko.infer_all` off the coding agent's critical path.
-- - Four tools (`memory_note`, `memory_zoom`, `memory_recall`, `memory_forget`),
--   with sub-agents structurally gated to read-only (`memory_zoom` +
--   `memory_recall`).
-- - Pre-compaction (`rewritten`) and post-run (`run_end`) distillation, plus
--   automatic VCS commit and file-edit staleness marks (`turn_end`,
--   `after_tool_result`).

local heiko = require("@heiko")
local memory = require("./memory")
local render = require("./render")
local tree = require("./tree")
local ui_notes = require("./ui_notes")
local ui_settings = require("./ui_settings")
local ui: any = heiko.ui

type MemoryEnv = {
	settings: { [string]: any },
	run: {
		id: string?,
		kind: string?,
		model: string?,
		external: boolean?,
	}?,
	project: {
		id: string,
		name: string?,
		repos: { any }?,
	}?,
	models: { any }?,
	now: any,
}

type GivenState = {
	project_count: number?,
	user_count: number?,
	had_omitted: boolean?,
	head: string?,
}

type PluginModel = {
	log: { any }?,
	effort: string?,
	own_from: number?,
	own_head: string?,
	turn_since: number?,
	given: GivenState?,
	notes: number?,
}

type DistillRequest = {
	saved: { { tool: string, details: any?, error: string? } },
	by: string,
}

type StepInput = {
	call: { [string]: any },
	result: { [string]: any }?,
}

type StartPlan = {
	effort: string?,
}

type BeforeRequest = {
	messages: number?,
}

type ToolResultEvent = {
	name: string,
	args: { path: unknown }?,
}

type TurnEndEvent = {
	commit: {
		paths: { string }?,
		change: string,
	}?,
}

type RewrittenInfo = {
	drops_conversation: boolean?,
}

type PageParams = {
	project: string?,
	note: string?,
	drafts: { [string]: string }?,
}

type RunEndEvent = {
	stop: string?,
	turns: number?,
}

type DeltaWake = {
	count: number,
	omitted_before: number,
	lines: { string },
}

local MAX_ROUNDS = 4
local EDITS: { string } = { "edit", "write" }
local USER: string = memory.USER

local TOOLS: { string } = { "memory_note", "memory_zoom", "memory_recall", "memory_forget" }
local DISTILL_TOOLS: { string } = { "memory_recall", "memory_zoom", "memory_note" }

local now_ms = heiko.now_ms
local without_nulls = heiko.values.strip_nulls

local function log(model: PluginModel, entry: { [string]: any }): ()
	local entries: { any } = model.log or {}
	model.log = entries
	table.insert(entries, entry)
end

local function need_string(args: { [string]: any }, key: string): string
	local value = args[key]
	if type(value) ~= "string" then
		error(`missing field \`{key}\``, 0)
	end
	return value
end

local function is_sub_agent(env: MemoryEnv?): boolean
	return env ~= nil and type(env.run) == "table" and env.run.kind == "sub_agent"
end

local function refuse_if_sub_agent(env: MemoryEnv?, tool_name: string): ()
	if is_sub_agent(env) then
		error(
			`{tool_name} is disabled in sub-agents (read-only memory access); report durable findings back to the parent run`,
			0
		)
	end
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
			error(`cannot supersede \`{USER}\` memory from project scope; pass \`scope = "user"\``, 0)
		end
		s = string.sub(s, #USER + 1)
	end
	local id = string.match(s, "^(%d+)$")
	if id == nil then
		error(string.format("%q is not a single memory id to supersede (pass an integer id like `12`)", tostring(raw)), 0)
	end
	return tonumber(id)
end

-- Tracks writes performed inside a plugin-owned `distill` coroutine so
-- `rewritten` and `run_end` can record transcript `"Saved"` marks.
local requests: { [thread]: DistillRequest } = setmetatable({}, { __mode = "k" }) :: any

local function saving(
	name: string,
	call: (args: { [string]: any }, env: MemoryEnv, request: DistillRequest?) -> (string, { [string]: any }?)
): (args: { [string]: any }?, _model: PluginModel, env: MemoryEnv) -> any
	return function(args: { [string]: any }?, _model: PluginModel, env: MemoryEnv): any
		local request = requests[coroutine.running()]
		local ok, answer, details = pcall(call, without_nulls(args or {}), env, request)
		if request ~= nil and name == "memory_note" then
			table.insert(request.saved, {
				tool = name,
				details = if ok then details else nil,
				error = if not ok then tostring(answer) else nil,
			})
		end
		if not ok then
			error(answer, 0)
		end
		return heiko.reply(answer, details or {})
	end
end

local function note_call(args: { [string]: any }, env: MemoryEnv, request: DistillRequest?): (string, { [string]: any })
	refuse_if_sub_agent(env, "memory_note")
	local text = need_string(args, "text")
	local scopes = memory.scopes(env)
	local scope, _, scope_err = memory.resolve(scopes, "", args.scope)
	if scope == nil then
		error(scope_err, 0)
	end
	local supersedes = parse_supersedes(args.supersedes, scope == scopes.user)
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
	local clean = (written.redacted or 0) == 0
	return render.render_noted(written),
		{
			id = written.qualified_id,
			prefix = written.prefix,
			text = if clean then written.text else nil,
			detail = if clean then written.detail else nil,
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
	local limit = math.clamp(math.floor(tonumber(args.limit) or 12), 1, 50)
	local regex_mode = args.regex == true
	local hits, err, total, has_more = memory.recall_all(memory.scopes(env), query, {
		regex = regex_mode,
		limit = limit,
		scope = args.scope,
	})
	if hits == nil then
		error(err, 0)
	end
	local ids: { string } = array({})
	local texts: { string } = array({})
	for _, hit in hits do
		table.insert(ids, `#{hit.id}`)
		table.insert(texts, `#{hit.id} {hit.entry.text or ""}`)
	end
	return render.render_hits(hits, total, has_more),
		{
			ids = ids,
			texts = texts,
			total = total or #hits,
			has_more = has_more == true,
			regex = regex_mode,
		}
end

local function forget_call(args: { [string]: any }, env: MemoryEnv): (string, { [string]: any })
	refuse_if_sub_agent(env, "memory_forget")
	local raw_id = need_string(args, "id")
	local scope, target, err = memory.resolve(memory.scopes(env), raw_id, args.scope)
	if scope == nil then
		error(err, 0)
	end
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

local function head_of(messages: { any }): string
	local first = messages[1]
	if first == nil then
		return ""
	end
	return string.sub(json.encode(first), 1, 300)
end

local function distill(model: PluginModel, _env: MemoryEnv, messages: { any }, prompt: string, by: string): ()
	local request: DistillRequest = { saved = {}, by = by }
	requests[coroutine.running()] = request
	local answer = heiko.infer({
		task = `<conversation>\n{render.serialize(messages)}\n</conversation>`,
		context = json.null,
		instructions = prompt,
		tools = DISTILL_TOOLS,
		wait_for = { "memory_recall", "memory_zoom" },
		rounds = MAX_ROUNDS,
		effort = "low",
	})
	requests[coroutine.running()] = nil
	local saved = request.saved
	if #saved > 0 then
		log(model, { kind = "saved", calls = saved })
	end
	if not answer.ok then
		local message = tostring(answer.error)
		if not string.find(message, "turned off", 1, true) then
			log(model, { kind = "error", message = message })
		end
	end
end

local function mark_stale(model: PluginModel, env: MemoryEnv, paths: { string }, why: string, written_by: number): ()
	local scopes = memory.scopes(env)
	local marked: { any } = {}
	local now: number = now_ms(env)
	for _, scope in { scopes.project, scopes.user } do
		if scope ~= nil then
			local ok, ids = pcall(function()
				return scope:mark_stale(paths, why, written_by, now)
			end)
			if not ok then
				log(model, { kind = "error", message = tostring(ids) })
			else
				for _, id in ids or {} do
					table.insert(marked, id)
				end
			end
		end
	end
	if #marked > 0 then
		log(model, { kind = "marked", notes = marked, why = why })
	end
end

-- Renders newly appended lines (`from_id .. count - 1`) for follow-up chat
-- turns so the Turn-1 wake prefix stays cached while post-run additions still
-- reach the next user message.
local function delta_wake(scope: any, from_id: number, max_lines: number): (DeltaWake?, number)
	if scope == nil then
		return nil, 0
	end
	local count: number = scope:count()
	if count <= from_id then
		return nil, count
	end
	local lo = math.max(from_id, count - max_lines)
	local entries = scope:entries({ lo = lo, hi = count, limit = max_lines, reverse = false })
	if #entries == 0 then
		return nil, count
	end
	local lines: { string } = {}
	for _, entry in entries do
		table.insert(lines, render.format_entry_line(entry, scope.prefix) :: any)
	end
	return {
		count = count,
		omitted_before = if lo > from_id then lo else 0,
		lines = lines,
	}, count
end

local plugin = heiko.plugin({
	uses = {
		store = true,
		search = true,
		chats = true,
		infer = true,
		model = "luna",
		transcript = true,
	},
	settings = {
		schema = {
			type = "object",
			properties = {
				after_each_run = { type = "boolean" },
				wake_lines = {
					type = "integer",
					minimum = tree.MIN_WAKE_LINES,
					maximum = tree.MAX_WAKE_LINES,
				},
			},
		},
		default = {
			after_each_run = true,
			wake_lines = tree.PROJECT_WAKE_LINES,
		},
		view = function(settings: { [string]: any }, _model: PluginModel, _env: MemoryEnv): any
			return ui_settings.pane(settings)
		end,
	},
	tools = {
		memory_note = {
			kind = "change",
			description = "Append one durable, non-obvious finding to chronological memory for future runs: an architectural decision and why, a hidden repository invariant, a non-default build/test command, a gotcha (symptom, cause, fix, and failed attempts not to repeat), or a lasting preference the user explicitly asked to keep. Keep `text` to one dense line (at most 280 UTF-8 bytes) so it fits the wake timeline; put exact commands, flags, versions, error strings, or multi-step details in `detail`, and tracked repository paths in `files`. If this finding replaces an outdated memory `#k`, pass `supersedes = k`. Never record task progress, TODOs, plans, git history, or facts trivially visible from `ls` or manifest files.",
			parameters = {
				type = "object",
				properties = {
					text = {
						type = "string",
						description = "One-line durable claim (at most 280 UTF-8 bytes, no line breaks)",
					},
					detail = {
						type = "string",
						description = "Optional full prose Markdown (exact commands, flags, versions, error strings, or attempts) shown when zoomed",
					},
					files = {
						type = "array",
						items = { type = "string" },
						description = "Optional repository file paths this memory depends on; edits or commits to them flag it as potentially stale",
					},
					supersedes = {
						type = { "integer", "string" },
						description = "Optional existing memory id (such as 12 or \"#12\" or \"user:3\") that this newer finding replaces",
					},
					scope = {
						type = "string",
						description = "project (default: this project) or user (strictly for lasting cross-project preferences about the person)",
					},
				},
				required = { "text" },
			},
			call = saving("memory_note", note_call),
			subject = "text",
			step = steps.memory_note,
		},
		memory_zoom = {
			kind = "look",
			description = "Drill one level deeper into a summary block (`\"16-31\"` -> its two child halves `#16-23` and `#24-31`, down to raw memory lines) or open a single memory (`\"42\"` or `\"user:3\"`) to read its full Markdown `detail`, provenance, supersession links, staleness notice, and tracked files.",
			parameters = {
				type = "object",
				properties = {
					id = {
						type = "string",
						description = "Block range (like \"16-31\" or \"#16-31\") or single memory id (like \"42\" or \"user:3\") copied from wake or recall",
					},
					scope = {
						type = "string",
						description = "Optional scope: project (default) or user (inferred automatically when `id` starts with `user:`)",
					},
				},
				required = { "id" },
			},
			call = saving("memory_zoom", zoom_call),
			subject = "id",
			step = steps.memory_zoom,
		},
		memory_recall = {
			kind = "search",
			description = "Search every raw memory headline, detail, and tracked file path across this project and user preferences (BM25 full-text search by default, or case-insensitive regular expression when `regex` is true). Use this whenever looking for a specific identifier, flag, path, or error string that may be compressed inside an older `#a-b` wake block.",
			parameters = {
				type = "object",
				properties = {
					query = {
						type = "string",
						description = "Words, identifiers, paths, error text, or regular expression (when `regex` is true) to search for",
					},
					regex = {
						type = "boolean",
						description = "When true, match `query` as a case-insensitive regular expression across all raw memories",
					},
					limit = {
						type = "integer",
						minimum = 1,
						maximum = 50,
						description = "Maximum matches to return (default 12, at most 50)",
					},
					scope = {
						type = "string",
						description = "Optional filter: project or user (searches both by default)",
					},
				},
				required = { "query" },
			},
			call = saving("memory_recall", recall_call),
			subject = "query",
			step = steps.memory_recall,
		},
		memory_forget = {
			kind = "change",
			description = "Invalidate a compressed summary block (`\"16-31\"` or `\"user:0-7\"`) and any larger ancestor summaries built from it when zooming reveals the summary dropped an important detail. Raw memories are never deleted; background compression rebuilds the dropped summaries cleanly.",
			parameters = {
				type = "object",
				properties = {
					id = {
						type = "string",
						description = "Aligned power-of-two block range (such as \"16-31\" or \"user:0-7\") to rebuild",
					},
					scope = {
						type = "string",
						description = "Optional scope: project (default) or user",
					},
				},
				required = { "id" },
			},
			call = saving("memory_forget", forget_call),
			subject = "id",
			step = steps.memory_forget,
		},
	},

	start = function(plan: StartPlan, state: PluginModel, env: MemoryEnv): any?
		local scopes = memory.scopes(env)
		state.effort = plan.effort
		state.own_from = nil
		state.turn_since = now_ms(env)

		local p_budget: number = ui_settings.wake_lines(env.settings)
		local u_budget: number = ui_settings.user_wake_lines(env.settings)
		local can_write = not is_sub_agent(env)

		local given = state.given
		if given ~= nil then
			if given.had_omitted then
				local p_wake = if scopes.project ~= nil then scopes.project:wake(p_budget) else nil
				local u_wake = if scopes.user ~= nil then scopes.user:wake(u_budget) else nil
				local p_count: number = if p_wake ~= nil then p_wake.count or 0 else 0
				local u_count: number = if u_wake ~= nil then u_wake.count or 0 else 0
				local still_omitted = ((if p_wake ~= nil then p_wake.omitted_before or 0 else 0) > 0)
					or ((if u_wake ~= nil then u_wake.omitted_before or 0 else 0) > 0)
				if not still_omitted then
					state.notes = if scopes.project ~= nil then p_count else u_count
					given.project_count = p_count
					given.user_count = u_count
					given.had_omitted = false
					state.given = given
					local ctx = render.start_context(p_wake, u_wake, can_write, false)
					if ctx == nil then
						return nil
					end
					return heiko.start({ context = { ctx } })
				end
			end
			local p_delta, p_count = delta_wake(scopes.project, given.project_count or 0, p_budget)
			local u_delta, u_count = delta_wake(scopes.user, given.user_count or 0, u_budget)
			state.notes = if scopes.project ~= nil then p_count else u_count
			given.project_count = p_count
			given.user_count = u_count
			state.given = given
			local ctx = render.start_context(p_delta, u_delta, can_write, true)
			if ctx == nil then
				return nil
			end
			return heiko.start({ context = { ctx } })
		end

		local p_wake = if scopes.project ~= nil then scopes.project:wake(p_budget) else nil
		local u_wake = if scopes.user ~= nil then scopes.user:wake(u_budget) else nil
		local p_count: number = if p_wake ~= nil then p_wake.count or 0 else 0
		local u_count: number = if u_wake ~= nil then u_wake.count or 0 else 0
		local had_omitted = ((if p_wake ~= nil then p_wake.omitted_before or 0 else 0) > 0)
			or ((if u_wake ~= nil then u_wake.omitted_before or 0 else 0) > 0)
		state.notes = if scopes.project ~= nil then p_count else u_count

		local ctx = render.start_context(p_wake, u_wake, can_write, false)
		if ctx == nil then
			return nil
		end
		state.given = {
			project_count = p_count,
			user_count = u_count,
			had_omitted = had_omitted,
		}
		local total = p_count + u_count
		if total > 0 then
			log(state, { kind = "recalled", memories = total })
		end
		return heiko.start({ context = { ctx } })
	end,

	before_request = function(request: BeforeRequest, model: PluginModel): nil
		if model.own_from ~= nil then
			return nil
		end
		local head = head_of(heiko.await(heiko.cmd.transcript({ from = 1, limit = 1 })))
		if model.own_from ~= nil then
			return nil
		end
		model.own_from = request.messages
		model.own_head = head
		local given = model.given
		if given ~= nil and given.head ~= nil and given.head ~= head then
			model.given = nil
		elseif given ~= nil then
			given.head = head
		end
		return nil
	end,

	after_tool_result = function(result: ToolResultEvent, model: PluginModel, env: MemoryEnv): nil
		if not table.find(EDITS, result.name) then
			return nil
		end
		local path = if result.args ~= nil then result.args.path else nil
		if type(path) ~= "string" then
			return nil
		end
		mark_stale(model, env, { path }, `{path} was edited after this memory was recorded`, now_ms(env))
		return nil
	end,

	turn_end = function(turn: TurnEndEvent, state: PluginModel, env: MemoryEnv): ()
		local commit = turn.commit
		if commit == nil or commit.paths == nil or #commit.paths == 0 then
			return
		end
		local written_by: number = state.turn_since or now_ms(env)
		state.turn_since = now_ms(env)
		mark_stale(
			state,
			env,
			commit.paths,
			`commit {string.sub(commit.change, 1, 12)} changed it`,
			written_by
		)
	end,

	rewritten = function(info: RewrittenInfo, model: PluginModel, env: MemoryEnv): ()
		model.own_from = 1
		if not info.drops_conversation then
			return
		end
		model.given = nil
		if is_sub_agent(env) then
			return
		end
		local ok, why = pcall(function()
			distill(model, env, heiko.await(heiko.cmd.transcript()), render.FLUSH_PROMPT, "agent")
		end)
		if not ok then
			log(model, { kind = "error", message = tostring(why) })
		end
	end,

	view = function(state: PluginModel, env: MemoryEnv): { [string]: any }
		local status = ui_notes.status(state.notes)
		local project_id: string? = if env.project ~= nil and env.project ~= json.null
			then env.project.id
			else nil
		return {
			status = if status then ui.status_line(status) else nil,
			notes = ui_notes.marks(state.log, project_id),
		}
	end,

	nav = { label = "Your notes", icon = "memory", page = "notes" },
	project_nav = { label = "Memory", page = "notes", icon = "memory" },
	project_menu = { label = "Memory", page = "notes", icon = "memory" },
	keys = { ["ctrl-2"] = "notes" },
	drafts = { ui_notes.SEARCH },
	tabs = { ui_notes.TABS },

	app = function(_: any, _model: PluginModel, _env: MemoryEnv): { [string]: any }
		local user = memory.user_scope()
		local meta = if user ~= nil then user:meta() else { count = 0 }
		return {
			nav = { detail = heiko.count.plural(meta.count, "memory", "memories") },
			you = { notes = meta.count, edited = meta.updated },
		}
	end,

	project_data = function(_: any, _model: PluginModel, env: MemoryEnv): { [string]: any }
		local scopes = memory.scopes(env)
		local meta = if scopes.project ~= nil then scopes.project:meta() else { count = 0 }
		return {
			nav = { detail = heiko.count.plural(meta.count, "memory", "memories") },
			notes = meta.count,
			edited = meta.updated,
		}
	end,

	pages = {
		notes = function(params: PageParams, _model: PluginModel, env: MemoryEnv): any
			local scopes = memory.scopes(env)
			local top: { any } = {}
			local now: number = now_ms(env)
			if params.project == nil then
				table.insert(top, ui_notes.yours() :: any)
				local u_budget: number = ui_settings.user_wake_lines(env.settings)
				return ui_notes.page(scopes.user, u_budget, now, params, top)
			end
			local p_budget: number = ui_settings.wake_lines(env.settings)
			return ui_notes.page(scopes.project, p_budget, now, params, top)
		end,
	},

	jobs = {
		memory = {
			every = 2,
			label = "Compressing memories",
			run = function(_: any, _model: PluginModel, env: MemoryEnv): ()
				if #(env.models or {}) == 0 then
					return
				end
				local with = { effort = "low" }
				local at_ms: number = now_ms(env)
				local function nap_if_pending(scope: any): ()
					if scope ~= nil then
						local meta = scope:meta()
						if tree.pending_count(meta.count, meta.levels) > 0 then
							scope:nap_batch(heiko.infer_all, with, tree.NAP_BATCH, at_ms)
						end
					end
				end
				nap_if_pending(memory.user_scope())
				for _, entry in heiko.store.projects() or {} do
					local pid: unknown = if type(entry) == "table" then entry.id else entry
					if type(pid) == "string" and pid ~= "" and pid ~= ".app" then
						nap_if_pending(memory.project_scope(pid))
					end
				end
			end,
		},
	},

	actions = {
		forget = function(args: { id: unknown, scope: string? }, _model: PluginModel, env: MemoryEnv): nil
			if type(args.id) ~= "string" or args.id == "" then
				return nil
			end
			local scopes = memory.scopes(env)
			local scope, target = memory.resolve(scopes, args.id, args.scope)
			if scope ~= nil and target ~= nil then
				scope:forget(target)
			end
			return nil
		end,
	},

	run_end = function(run: RunEndEvent?, model: PluginModel, env: MemoryEnv): ()
		if not env.settings.after_each_run or is_sub_agent(env) then
			return
		end
		if env.run ~= nil and env.run.external then
			return
		end
		if type(run) == "table" and run.stop == "Cancelled" then
			return
		end
		local from = model.own_from or 1
		if model.own_head ~= nil then
			local first = heiko.await(heiko.cmd.transcript({ from = 1, limit = 1 }))
			if model.own_head ~= head_of(first) then
				from = 1
			end
		end
		local own: { any } = heiko.await(heiko.cmd.transcript({ from = from }))
		if #own == 0 then
			return
		end
		local non_memory_calls = 0
		local user_messages = 0
		local user_chars = 0
		local durable_signal = false
		for _, message in own do
			if message.role == "user" then
				local raw = string.gsub(message.text or "", "<memory[ >].-</memory>%s*", "")
				if raw ~= "" then
					user_messages += 1
					local t = string.lower(raw)
					user_chars += #t
					if
						string.find(t, "always", 1, true)
						or string.find(t, "never", 1, true)
						or string.find(t, "prefer", 1, true)
						or string.find(t, "remember", 1, true)
						or string.find(t, "convention", 1, true)
						or string.find(t, "from now on", 1, true)
					then
						durable_signal = true
					end
				end
			elseif message.role == "assistant" then
				for _, call in message.calls or {} do
					if not table.find(TOOLS, call.name) then
						non_memory_calls += 1
					end
				end
			end
		end
		local multi_turn = type(run) == "table" and (run.turns or 0) >= 2
		if non_memory_calls == 0 and not multi_turn and not durable_signal and user_messages < 2 and user_chars < 240 then
			return
		end
		distill(model, env, own, render.CONSOLIDATE_PROMPT, "inferred")
	end,
})

return plugin
