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

local heiko = require("heiko")
local host = require("host")
local import = require("import")
local memory = require("memory")
local render = require("render")
local tree = require("tree")
local ui_import = require("ui_import")
local ui_notes = require("ui_notes")
local ui_settings = require("ui_settings")
local ui = heiko.ui

local MAX_ROUNDS = 4
local EDITS = { "edit", "write" }
local USER = memory.USER

local TOOLS = { "memory_note", "memory_zoom", "memory_recall", "memory_forget" }
local DISTILL_TOOLS = { "memory_recall", "memory_zoom", "memory_note" }

local FAMILIES = ui_settings.FAMILIES
local EFFORTS = ui_settings.EFFORTS

local now_ms = heiko.now_ms
local without_nulls = heiko.values.strip_nulls

local function log(model, entry)
	model.log = model.log or {}
	table.insert(model.log, entry)
end

local function need_string(args, key)
	if type(args[key]) ~= "string" then
		error("missing field `" .. key .. "`", 0)
	end
	return args[key]
end

local function is_sub_agent(env)
	return env ~= nil and type(env.run) == "table" and env.run.kind == "sub_agent"
end

local function refuse_if_sub_agent(env, tool_name)
	if is_sub_agent(env) then
		error(
			tool_name
				.. " is disabled in sub-agents (read-only memory access); report durable findings back to the parent run",
			0
		)
	end
end

local function parse_supersedes(raw, want_user_scope)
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
	local s = heiko.text.trim(raw)
	if s == "" then
		return nil
	end
	if string.sub(s, 1, 1) == "#" then
		s = string.sub(s, 2)
	end
	if heiko.text.starts_with(s, USER) then
		if not want_user_scope then
			error("cannot supersede `" .. USER .. "` memory from project scope; pass `scope = \"user\"`", 0)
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
local requests = setmetatable({}, { __mode = "k" })

local function saving(name, call)
	return function(args, _model, env)
		local request = requests[coroutine.running()]
		local ok, answer, details = pcall(call, without_nulls(args or {}), env, request)
		if request and name == "memory_note" then
			table.insert(request.saved, {
				tool = name,
				details = ok and details or nil,
				error = not ok and tostring(answer) or nil,
			})
		end
		if not ok then
			error(answer, 0)
		end
		return heiko.reply(answer, details or {})
	end
end

local function select_write_scope(scopes, scope_arg)
	local name = scope_arg
	if name == nil or name == "repository" then
		name = "project"
	end
	if name == "user" then
		if scopes.user == nil then
			error("user memory store is unavailable", 0)
		end
		return scopes.user, true
	elseif name == "project" then
		if scopes.project == nil then
			if scope_arg == nil and scopes.user ~= nil then
				return scopes.user, true
			end
			error("this run is not inside a project; pass `scope = \"user\"`", 0)
		end
		return scopes.project, false
	end
	error(string.format("%q is not a valid scope: use `project` or `user`", tostring(scope_arg)), 0)
end

local function note_call(args, env, request)
	refuse_if_sub_agent(env, "memory_note")
	local text = need_string(args, "text")
	local scopes = memory.scopes(env)
	local scope, is_user = select_write_scope(scopes, args.scope)
	local supersedes = parse_supersedes(args.supersedes, is_user)
	local at_ms = now_ms(env)
	local date_str = memory.date_of(env, at_ms)
	local by = request and request.by or "agent"
	local written, why = scope:note({
		text = text,
		detail = args.detail,
		files = args.files,
		supersedes = supersedes,
		source = {
			by = by,
			run = env.run and env.run.id or nil,
			model = env.run and env.run.model or nil,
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
			text = clean and written.text or nil,
			detail = clean and written.detail or nil,
			files = written.files,
			supersedes = written.supersedes,
			redacted = written.redacted,
		}
end

local function zoom_call(args, env)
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

local function recall_call(args, env)
	local query = need_string(args, "query")
	local limit = math.clamp(math.floor(tonumber(args.limit) or 12), 1, 50)
	local regex_mode = args.regex == true
	local hits, err, total = memory.recall_all(memory.scopes(env), query, {
		regex = regex_mode,
		limit = limit,
		scope = args.scope,
	})
	if hits == nil then
		error(err, 0)
	end
	local ids, texts = array({}), array({})
	for _, hit in ipairs(hits) do
		table.insert(ids, "#" .. hit.id)
		table.insert(texts, "#" .. hit.id .. " " .. (hit.entry.text or ""))
	end
	return render.render_hits(hits, total),
		{
			ids = ids,
			texts = texts,
			total = total or #hits,
			regex = regex_mode,
		}
end

local function forget_call(args, env)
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
	local names = array({})
	for _, b in ipairs(dropped) do
		table.insert(names, "#" .. scope.prefix .. tree.format_id(b[1], b[2]))
	end
	local first = names[1] or ("#" .. scope.prefix .. target)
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

local function lines_of(text)
	local _, breaks = string.gsub(text or "", "\n", "")
	return breaks + 1
end

local steps = {}

function steps.memory_note(input)
	local written = input.result or {}
	local id_stamp = "#" .. tostring(written.id or "?")
	if written.supersedes ~= nil then
		id_stamp ..= " · supersedes #" .. tostring(written.prefix or "") .. tostring(written.supersedes)
	end
	if (written.redacted or 0) > 0 then
		return {
			subject = "#" .. tostring(written.id or "?"),
			receipt = { ui.receipt.stamp(id_stamp .. " · redacted", "warn") },
		}
	end
	return {
		subject = written.text or ("#" .. tostring(written.id or "?")),
		receipt = { ui.receipt.stamp(id_stamp) },
		body = written.detail and ui.form.code("markdown", written.detail) or nil,
	}
end

function steps.memory_zoom(input)
	local zoomed = input.result or {}
	local text = zoomed.text or ""
	return {
		subject = "#" .. tostring(zoomed.id or input.call.id or "?"),
		receipt = { ui.receipt.count(lines_of(text), "line") },
		body = ui.form.code("markdown", text),
	}
end

function steps.memory_recall(input)
	local found = input.result or {}
	local texts = found.texts or {}
	return {
		subject = input.call.query,
		receipt = { ui.receipt.count(#texts, "memory") },
		body = #texts > 0 and ui.form.names(texts, "memory") or nil,
	}
end

function steps.memory_forget(input)
	local res = input.result or {}
	local blocks = res.blocks or {}
	return {
		subject = "#" .. tostring(res.id or input.call.id or "?"),
		receipt = { ui.receipt.count(res.dropped or #blocks, "block") },
		body = #blocks > 0 and ui.form.names(blocks, "block") or nil,
	}
end

local function writer(model_, env)
	local picked = ui_settings.model(env.settings, env.models)
	if picked then
		return picked
	end
	return { model = nil, effort = model_ and model_.effort or nil }
end

local function head_of(messages)
	local first = messages[1]
	if first == nil then
		return ""
	end
	return string.sub(json.encode(first), 1, 300)
end

local function distill(model, env, messages, prompt, by)
	local with = writer(model, env)
	local request = { saved = {}, by = by }
	requests[coroutine.running()] = request
	local answer = heiko.infer({
		task = "<conversation>\n" .. render.serialize(messages) .. "\n</conversation>",
		context = json.null,
		instructions = prompt,
		tools = DISTILL_TOOLS,
		wait_for = { "memory_recall", "memory_zoom" },
		rounds = MAX_ROUNDS,
		model = with.model,
		effort = with.effort,
	})
	requests[coroutine.running()] = nil
	local saved = request.saved
	if #saved > 0 then
		log(model, { kind = "saved", calls = saved })
	end
	if not answer.ok then
		log(model, { kind = "error", message = tostring(answer.error) })
	end
end

local function mark_stale(model, env, paths, why, written_by)
	local scopes = memory.scopes(env)
	local marked = {}
	local now = now_ms(env)
	for _, scope in ipairs({ scopes.project, scopes.user }) do
		if scope then
			local ok, ids = pcall(function()
				return scope:mark_stale(paths, why, written_by, now)
			end)
			if not ok then
				log(model, { kind = "error", message = tostring(ids) })
			else
				for _, id in ipairs(ids or {}) do
					table.insert(marked, id)
				end
			end
		end
	end
	if #marked > 0 then
		log(model, { kind = "marked", notes = marked, why = why })
	end
end

-- External agent import wiring (ADR 0044) -------------------------------------

local CLAUDE, CODEX, ANTIGRAVITY, ANTIGRAVITY_CLI =
	"~/.claude", "~/.codex", "~/.gemini/antigravity", "~/.gemini/antigravity-cli"

local function repositories_of(env)
	local names, seen = {}, {}
	local list = nil
	if env and type(env.project) == "table" and env.project ~= json.null and type(env.project.repos) == "table" then
		list = env.project.repos
	elseif env and type(env.run) == "table" and type(env.run.repos) == "table" then
		list = env.run.repos
	end
	for _, repo in ipairs(list or {}) do
		if type(repo) == "table" and type(repo.name) == "string" and repo.name ~= "" and not seen[repo.name] then
			seen[repo.name] = true
			table.insert(names, repo.name)
		end
	end
	return names
end

local function env_of(env, roots)
	local files = host.files
	roots = roots or files.roots()
	local home = nil
	if roots[CLAUDE] then
		home = string.sub(roots[CLAUDE], 1, #roots[CLAUDE] - #"/.claude")
	elseif roots[CODEX] then
		home = string.sub(roots[CODEX], 1, #roots[CODEX] - #"/.codex")
	elseif roots[ANTIGRAVITY] then
		home = string.sub(roots[ANTIGRAVITY], 1, #roots[ANTIGRAVITY] - #"/.gemini/antigravity")
	elseif roots[ANTIGRAVITY_CLI] then
		home = string.sub(roots[ANTIGRAVITY_CLI], 1, #roots[ANTIGRAVITY_CLI] - #"/.gemini/antigravity-cli")
	end
	local repos = files.repositories and files.repositories() or {}
	local at_ms = now_ms(env)
	local date_str = memory.date_of(env, at_ms)
	local function opened(scope)
		if scope == nil then
			return nil
		end
		local notes = import.notes(scope)
		notes.write = function(draft, _now)
			local written, why, kind = scope:note(draft, at_ms, date_str)
			if written == nil and kind == "refused" then
				return nil, { refused = why }
			end
			return written, why
		end
		return notes
	end
	return {
		files = files,
		app_store = heiko.store.app,
		home = home,
		now = heiko.now(env),
		repos = repos,
		scope = function(scope)
			if scope == "you" then
				return opened(memory.user_scope())
			end
			local opt = heiko.values.opt
			local listed = {}
			for _, repo in ipairs(repos) do
				table.insert(listed, {
					id = opt(repo.id),
					name = opt(repo.name),
					project = opt(repo.project),
					folder = opt(repo.folder),
					remote = opt(repo.remote),
					normalized = opt(repo.normalized),
				})
			end
			local by = import.claim(scope.place, listed)
			if by == nil then
				return nil
			end
			local project_id = by.project or by.id or by.name
			if type(project_id) ~= "string" or project_id == "" then
				return nil
			end
			return opened(memory.project_scope(project_id))
		end,
		infer = heiko.infer,
		writer = ui_settings.model(env.settings, env.models),
		signed_in = #(env.models or {}) > 0,
	}
end

local function saved_setup_choice()
	local raw = import.saved_setup_choice({ app_store = heiko.store.app })
	if raw == nil then
		return nil
	end
	return ui_import.choice(raw)
end

local function setup_choice()
	return saved_setup_choice() or ui_import.choice(nil)
end

local function banners_of(env, imports)
	local out = {}
	for _, name in ipairs(repositories_of(env)) do
		local banner = (imports.banners or {})[name]
		if banner then
			table.insert(out, { repository = name, banner = banner })
		end
	end
	return out
end

-- Renders newly appended lines (`from_id .. count - 1`) for follow-up chat
-- turns so the Turn-1 wake prefix stays cached while post-run additions still
-- reach the next user message.
local function delta_wake(scope, from_id, max_lines)
	if scope == nil then
		return nil, 0
	end
	local count = scope:count()
	if count <= from_id then
		return nil, count
	end
	local lo = math.max(from_id, count - max_lines)
	local entries = scope:entries({ lo = lo, hi = count, limit = max_lines, reverse = false })
	if #entries == 0 then
		return nil, count
	end
	local lines = {}
	for _, entry in ipairs(entries) do
		table.insert(lines, render.format_entry_line(entry, scope.prefix))
	end
	return {
		count = count,
		omitted_before = lo > from_id and lo or 0,
		lines = lines,
	}, count
end

local plugin = heiko.plugin({
	uses = {
		store = true,
		chats = true,
		files = {
			"repository",
			CLAUDE,
			CODEX,
			ANTIGRAVITY,
			ANTIGRAVITY_CLI,
		},
		infer = true,
		transcript = true,
	},
	settings = {
		schema = {
			type = "object",
			properties = {
				family = { type = "string", enum = FAMILIES },
				reasoning = { type = "string", enum = EFFORTS },
				follow_chat = { type = "boolean" },
				after_each_run = { type = "boolean" },
				wake_lines = {
					type = "integer",
					minimum = tree.MIN_WAKE_LINES,
					maximum = tree.MAX_WAKE_LINES,
				},
			},
		},
		default = {
			family = "luna",
			reasoning = "low",
			follow_chat = false,
			after_each_run = true,
			wake_lines = tree.PROJECT_WAKE_LINES,
		},
		view = function(settings, _model, env)
			return ui_settings.pane(settings, env.models)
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

	start = function(plan, state, env)
		local scopes = memory.scopes(env)
		state.effort = plan.effort
		state.own_from = nil
		state.turn_since = now_ms(env)

		local p_budget = ui_settings.wake_lines(env.settings)
		local u_budget = ui_settings.user_wake_lines(env.settings)
		local can_write = not is_sub_agent(env)

		local given = state.given
		if given ~= nil then
			local p_delta, p_count = delta_wake(scopes.project, given.project_count or 0, p_budget)
			local u_delta, u_count = delta_wake(scopes.user, given.user_count or 0, u_budget)
			state.notes = scopes.project and p_count or u_count
			given.project_count = p_count
			given.user_count = u_count
			state.given = given
			local ctx = render.start_context(p_delta, u_delta, can_write)
			if ctx == nil then
				return nil
			end
			return heiko.start({ context = { ctx } })
		end

		local p_wake = scopes.project and scopes.project:wake(p_budget) or nil
		local u_wake = scopes.user and scopes.user:wake(u_budget) or nil
		local p_count = p_wake and p_wake.count or 0
		local u_count = u_wake and u_wake.count or 0
		state.notes = scopes.project and p_count or u_count

		local ctx = render.start_context(p_wake, u_wake, can_write)
		if ctx == nil then
			return nil
		end
		state.given = {
			project_count = p_count,
			user_count = u_count,
		}
		local total = p_count + u_count
		log(state, { kind = "recalled", memories = total })
		return heiko.start({ context = { ctx } })
	end,

	before_request = function(request, model)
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

	after_tool_result = function(result, model, env)
		if not table.find(EDITS, result.name) then
			return nil
		end
		local path = result.args and result.args.path
		if type(path) ~= "string" then
			return nil
		end
		mark_stale(model, env, { path }, path .. " was edited after this memory was recorded", now_ms(env))
		return nil
	end,

	turn_end = function(turn, state, env)
		local commit = turn.commit
		if commit == nil or #(commit.paths or {}) == 0 then
			return
		end
		local written_by = state.turn_since or now_ms(env)
		state.turn_since = now_ms(env)
		mark_stale(
			state,
			env,
			commit.paths,
			"commit " .. string.sub(commit.change, 1, 12) .. " changed it",
			written_by
		)
	end,

	rewritten = function(info, model, env)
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

	view = function(state, env)
		local status = ui_notes.status(state.notes)
		return {
			status = status and ui.status_line(status) or nil,
			notes = ui_notes.marks(state.log, env.project and env.project ~= json.null and env.project.id or nil),
		}
	end,

	nav = { label = "Your notes", icon = "memory", page = "notes" },
	project_nav = { label = "Memory", page = "notes", icon = "memory" },
	project_menu = { label = "Memory", page = "notes", icon = "memory" },
	keys = { ["ctrl-2"] = "notes" },
	drafts = { ui_notes.SEARCH },
	tabs = { ui_notes.TABS },

	app = function(_, _model, env)
		local user = memory.user_scope()
		local meta = user and user:meta() or { count = 0 }
		local imports = import.imports(env_of(env))
		return {
			nav = { detail = heiko.count.plural(meta.count, "memory", "memories") },
			you = { notes = meta.count, edited = meta.updated },
			imports = imports,
			menu = ui_import.menu(imports),
			choice = setup_choice(),
		}
	end,

	setup = function(app, _model, env)
		if app == nil or app == json.null or app.imports == nil then
			return nil
		end
		local picked = {}
		for _, repo in ipairs(env.run.picked or {}) do
			table.insert(picked, {
				name = repo.name,
				folder = repo.folder ~= json.null and repo.folder or nil,
				remote = repo.remote ~= json.null and repo.remote or nil,
			})
		end
		return ui_import.setup(app.imports, picked, ui_import.choice(app.choice))
	end,

	project_data = function(_, _model, env)
		local scopes = memory.scopes(env)
		local meta = scopes.project and scopes.project:meta() or { count = 0 }
		local imports = import.imports(env_of(env))
		local banners = banners_of(env, imports)
		return {
			nav = { detail = heiko.count.plural(meta.count, "memory", "memories") },
			notes = meta.count,
			edited = meta.updated,
			banners = #banners > 0 and banners or nil,
		}
	end,

	pages = {
		notes = function(params, _model, env)
			local scopes = memory.scopes(env)
			local imports = import.imports(env_of(env))
			local top = {}
			local progress = ui_import.progress(imports)
			if progress ~= nil then
				table.insert(top, progress)
			end
			local now = now_ms(env)
			if params.project == nil then
				table.insert(top, ui_notes.yours())
				local u_budget = ui_settings.user_wake_lines(env.settings)
				return ui_notes.page(scopes.user, u_budget, now, params, top, ui_import.import_button(imports))
			end
			for _, known in ipairs(banners_of(env, imports)) do
				table.insert(top, ui_import.banner(known.repository, imports))
			end
			local p_budget = ui_settings.wake_lines(env.settings)
			return ui_notes.page(scopes.project, p_budget, now, params, top, ui_import.import_button(imports))
		end,
	},

	jobs = {
		memory = {
			every = 2,
			label = "Compressing memories",
			run = function(_, _model, env)
				if #(env.models or {}) == 0 then
					return
				end
				local with = ui_settings.model(env.settings, env.models)
				if with == nil then
					local first = env.models[1]
					with = { model = first and first.id or nil, effort = nil }
				end
				local at_ms = now_ms(env)
				local user = memory.user_scope()
				if user ~= nil then
					local meta = user:meta()
					if tree.pending_count(meta.count, meta.levels) > 0 then
						user:nap_batch(heiko.infer_all, with, tree.NAP_BATCH, at_ms)
					end
				end
				for _, entry in ipairs(heiko.store.projects() or {}) do
					local pid = type(entry) == "table" and entry.id or entry
					if type(pid) == "string" and pid ~= "" and pid ~= ".app" then
						local scope = memory.project_scope(pid)
						if scope ~= nil then
							local meta = scope:meta()
							if tree.pending_count(meta.count, meta.levels) > 0 then
								scope:nap_batch(heiko.infer_all, with, tree.NAP_BATCH, at_ms)
							end
						end
					end
				end
			end,
		},
		[import.JOB] = {
			every = 1,
			label = import.LABEL,
			run = function(_, model, env)
				local now = heiko.now(env)
				if not model.flushing_held and type(model.scan_at) == "number" and now - model.scan_at < import.RESCAN then
					local checkpoint = import.checkpoint({ app_store = heiko.store.app })
					if checkpoint.running == nil then
						return
					end
				end
				import.tick(env_of(env), model)
			end,
		},
	},

	actions = {
		forget = function(args, _model, env)
			if type(args.id) ~= "string" or args.id == "" then
				return nil
			end
			local scopes = memory.scopes(env)
			local scope = scopes.project or scopes.user
			if scope ~= nil then
				scope:forget(args.id)
			end
			return nil
		end,
		act = function(args, _model, env)
			if type(args.act) ~= "table" and type(args.act) ~= "string" then
				return nil
			end
			import.act(env_of(env), args.act)
			return nil
		end,
		import = function(args, _model, env)
			local request = table.clone(args.request or {})
			request.act = "import"
			import.act(env_of(env), request)
			return nil
		end,
		setup_choose = function(args)
			import.save_setup_choice({ app_store = heiko.store.app }, args.choice or {})
			return nil
		end,
		setup_start = function(args, _model, env)
			local saved = saved_setup_choice()
			local request = nil
			if saved ~= nil then
				local any_part = false
				for _, on in pairs(saved.parts) do
					if on then
						any_part = true
						break
					end
				end
				if any_part then
					request = {
						parts = saved.parts,
						others = saved.others,
						only = (type(args.request) == "table" and args.request.only) or nil,
					}
				end
			elseif args.request ~= nil and args.request ~= json.null then
				request = table.clone(args.request)
			end
			if request ~= nil then
				request.act = "import"
				import.act(env_of(env), request)
			end
			heiko.give(heiko.cmd.interface("setup_done"))
		end,
	},

	run_end = function(run, model, env)
		if not env.settings.after_each_run or is_sub_agent(env) then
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
		local own = heiko.await(heiko.cmd.transcript({ from = from }))
		if #own == 0 then
			return
		end
		local non_memory_calls = 0
		local user_messages = 0
		local user_chars = 0
		local durable_signal = false
		for _, message in ipairs(own) do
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
				for _, call in ipairs(message.calls or {}) do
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
