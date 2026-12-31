--!strict
-- heiko-memory: SQLite-backed hierarchical chronological memory (OptMem).
--
-- Architecture:
-- - Chronological log (`log:<id>`) + power-of-two binary summary tree
--   (`tree:<size>:<k>`) stored in `heiko.store` (per workspace) and
--   `heiko.store.app` (shared user preferences).
-- - Zero-turn `start` wake: injects the age-decayed hierarchical cover of
--   `owner` and `user` memories directly into Turn 1 context (with prompt-cache
--   deduplication across subsequent turns of the same chat), never failing or
--   blocking when tail blocks are still merging.
-- - Background parallel `nap` job (`jobs.memory`): compresses pending blocks
--   asynchronously via `heiko.infer_all` off the coding agent's critical path.
-- - Chronological memory tools and an editable context file for named agents.
-- - Pre-compaction (`rewritten`) and post-run (`run_end`) distillation, plus
--   automatic VCS commit and file-edit staleness marks (`turn_end`,
--   `after_tool_result`).

local heiko = require("@heiko")
local context = require("./context")
local entries = require("./entries")
local memory = require("./memory")
local render = require("./render")
local tools = require("./tools")
local tree = require("./tree")
local ui_notes = require("./ui_notes")
local ui_settings = require("./ui_settings")
local schema = heiko.schema
local ui: any = heiko.ui

type MemoryEnv = tools.MemoryEnv
type DistillRequest = tools.DistillRequest

type GivenState = {
	brief: string?,
	owner: memory.Cursor?,
	user: memory.Cursor,
	head: string?,
}

type PluginModel = {
	log: { ui_notes.MarkEntry }?,
	own_from: number?,
	own_head: string?,
	turn_since: number?,
	given: GivenState?,
	notes: number?,
}

type BeforeRequest = {
	messages: number?,
}

type ToolResultEvent = {
	ok: boolean,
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

type RunEndEvent = {
	stop: string?,
	turns: number?,
}

local MAX_ROUNDS = 4
local EDITS: { string } = { "edit", "write" }

local TOOLS: { string } = { "memory_context", "memory_note", "memory_zoom", "memory_recall", "memory_forget" }

local now_ms = heiko.now_ms
local keeps_shared = tools.keeps_shared

local function log(model: PluginModel, entry: ui_notes.MarkEntry): ()
	local items: { ui_notes.MarkEntry } = model.log or {}
	model.log = items
	table.insert(items, entry)
end

local function head_of(messages: { any }): string
	local first = messages[1]
	if first == nil then
		return ""
	end
	return string.sub(json.encode(first), 1, 300)
end

local function distill(model: PluginModel, env: MemoryEnv, messages: { any }, prompt: string, by: string): ()
	local transcript, has_person = render.serialize(messages)
	local request: DistillRequest = { saved = {}, by = by, has_person = has_person }
	if not keeps_shared(env) or not request.has_person then
		prompt ..= "\nShared preferences are read-only here. Write only to owner scope."
	end
	local answer = heiko.infer({
		task = `<conversation>\n{transcript}\n</conversation>`,
		context = json.null,
		instructions = prompt,
		tools = tools.distill_tools(request),
		wait_for = { "memory_recall", "memory_zoom" },
		rounds = MAX_ROUNDS,
		effort = "low",
	})
	local saved = request.saved
	if #saved > 0 then
		log(model, { kind = "saved", notes = saved })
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
	local now = now_ms(env)
	for _, scope in { scopes.owner, if keeps_shared(env) then scopes.user else nil } do
		if scope then
			local ok, result = pcall(scope.mark_stale, scope, paths, why, written_by, now)
			if not ok then
				log(model, { kind = "error", message = tostring(result) })
			end
		end
	end
end

local plugin = heiko.plugin({
	uses = {
		files = { { "agent-memory", write = true } },
		store = true,
		search = true,
		owner_stores = true,
		infer = true,
		model = "luna",
		transcript = true,
	},
	settings = {
		schema = schema.object({
			after_each_run = schema.boolean(),
			wake_lines = schema.integer(nil, {
				minimum = tree.MIN_WAKE_LINES,
				maximum = tree.MAX_WAKE_LINES,
			}),
		}),
		default = {
			after_each_run = false,
			wake_lines = tree.OWNER_WAKE_LINES,
		},
		view = function(settings: { [string]: any }, _model: PluginModel, _env: MemoryEnv): any
			return ui_settings.pane(settings)
		end,
	},
	tools = tools.declarations,

	start = function(_: any, state: PluginModel, env: MemoryEnv): any?
		local scopes = memory.scopes(env)
		state.own_from = nil
		state.turn_since = now_ms(env)

		local given = state.given
		local owner: memory.Cursor? = nil
		local owner_wake: entries.WakeView? = nil
		if scopes.owner then
			owner, owner_wake = scopes.owner:advance(ui_settings.wake_lines(env.settings), if given then given.owner else nil)
		end
		local user, user_wake = scopes.user:advance(ui_settings.user_wake_lines(env.settings), if given then given.user else nil)
		state.notes = if owner then owner.count else user.count

		local total = user.count + (if owner then owner.count else 0)
		if not given and total > 0 then
			log(state, { kind = "recalled", memories = total })
		end
		local stamp = if given then given.brief else nil
		local brief: context.Update? = nil
		if scopes.owner then
			local why: string?
			stamp, brief, why = context.refresh(stamp)
			if why then log(state, { kind = "error", message = why }) end
		end
		state.given = { owner = owner, user = user, brief = stamp, head = if given then given.head else nil }
		local ctx = render.start_context(owner_wake, user_wake, given ~= nil, brief)
		return if ctx then heiko.start({ context = { ctx } }) else nil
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
		if not result.ok or not table.find(EDITS, result.name) then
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
		local ok, why = pcall(function()
			distill(model, env, heiko.await(heiko.cmd.transcript()), render.FLUSH_PROMPT, "agent")
		end)
		if not ok then
			log(model, { kind = "error", message = tostring(why) })
		end
	end,

	view = function(state: PluginModel, env: MemoryEnv): { [string]: any }
		local status = ui_notes.status(state.notes)
		local owner_id: string? = if env.owner ~= nil and env.owner ~= json.null
			then env.owner.id
			else nil
		return {
			status = if status then ui.status_line(status) else nil,
			notes = ui_notes.marks(state.log or {}, owner_id),
		}
	end,

	owner_nav = { label = "Memory", page = "notes", icon = "memory" },
	drafts = { ui_notes.SEARCH },
	tabs = { ui_notes.TABS },

	app = function(_: any, _model: PluginModel, _env: MemoryEnv): { [string]: any }
		local meta = memory.user_scope():meta()
		return {
			nav = { detail = heiko.count.plural(meta.count, "memory", "memories") },
			you = { notes = meta.count, edited = meta.updated },
		}
	end,

	owner_data = function(_: any, _model: PluginModel, env: MemoryEnv): { [string]: any }
		local meta = assert(memory.scopes(env).owner):meta()
		return {
			nav = { detail = heiko.count.plural(meta.count, "memory", "memories") },
			notes = meta.count,
			edited = meta.updated,
		}
	end,

	pages = {
		notes = function(params: ui_notes.PageParams, _model: PluginModel, env: MemoryEnv): any
			if params.owner == nil then
				return ui_notes.page(memory.user_scope(), ui_settings.user_wake_lines(env.settings), now_ms(env), params)
			end
			local scope = assert(memory.scopes(env).owner)
			return ui_notes.page(scope, ui_settings.wake_lines(env.settings), now_ms(env), params)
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
				local function nap(scope: memory.Scope)
					scope:nap_batch(heiko.infer_all, with, tree.NAP_BATCH, at_ms)
				end
				nap(memory.user_scope())
				for _, owner in heiko.store.owners() do
					nap(memory.owner_scope(owner))
				end
			end,
		},
	},

	actions = {
		remember = function(args: { text: unknown }, _model: PluginModel, env: MemoryEnv): nil
			if type(args.text) ~= "string" or args.text == "" then
				error("Enter a memory note", 0)
			end
			local scope = assert(memory.scopes(env).owner)
			local at_ms: number = now_ms(env)
			local date_str: string = memory.date_of(env, at_ms)
			local written, why = scope:note({
				text = args.text,
				source = { by = "app" },
			}, at_ms, date_str)
			if written == nil then
				error(why, 0)
			end
			return nil
		end,
		forget = function(args: { id: unknown, scope: string? }, _model: PluginModel, env: MemoryEnv): nil
			if type(args.id) ~= "string" or args.id == "" then
				return nil
			end
			local scopes = memory.scopes(env)
			local scope, target = memory.resolve(scopes, args.id, args.scope)
			if scope ~= nil and target ~= nil and (scope ~= scopes.user or env.owner == nil or keeps_shared(env)) then
				scope:forget(target)
			end
			return nil
		end,
	},

	run_end = function(run: RunEndEvent?, model: PluginModel, env: MemoryEnv): ()
		if not env.settings.after_each_run then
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
			if render.from_person(message) then
				local raw = render.input(message)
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
