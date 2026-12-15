-- Commands, awaiting them, and a plugin's actor (ADR 0056), installed
-- into `heiko` by the `heiko` module: `heiko.cmd`, `heiko.await`, `heiko.all`,
-- `heiko.give`, `heiko.log` and `heiko._actor`.

return function(heiko, helpers)
local tool_text = helpers.tool_text

-- Commands (ADR 0056): every effect a hook has, as data. A hook awaits
-- one with `heiko.await`, which gives its answer, or gives one that needs
-- none with `heiko.give`. The host carries them out; `op` is the host call
-- it makes, with `args`.
local cmd = {}
heiko.cmd = cmd

local function command(op, args)
	return { op = op, args = args or {} }
end

-- What `commit` sends: what it expects, by key; what
-- it puts, by key; and the keys it deletes.
local function commit_args(spec)
	local expect = {}
	for key, value in pairs(spec.expect or {}) do
		expect[tostring(key)] = value
	end
	local put = {}
	for key, value in pairs(spec.put or {}) do
		put[tostring(key)] = value
	end
	local delete = array({})
	for _, key in ipairs(spec.delete or {}) do
		table.insert(delete, tostring(key))
	end
	return { expect = expect, put = put, delete = delete }
end

local function list_args(prefix, opts, extra)
	local args = extra or {}
	args.prefix = tostring(prefix or "")
	if type(opts) == "table" then
		if opts.from ~= nil then
			args.from = tostring(opts.from)
		end
		if opts.to ~= nil then
			args.to = tostring(opts.to)
		end
		if opts.limit ~= nil then
			args.limit = math.floor(tonumber(opts.limit) or 0)
		end
		if opts.reverse ~= nil then
			args.reverse = opts.reverse == true
		end
	end
	return args
end

local function search_args(prefix, query, opts, extra)
	local args = extra or {}
	args.prefix = tostring(prefix or "")
	args.query = tostring(query or "")
	if type(opts) == "table" then
		if opts.regex ~= nil then
			args.regex = opts.regex == true
		end
		if opts.limit ~= nil then
			args.limit = math.floor(tonumber(opts.limit) or 20)
		end
	end
	return args
end

local function keys_list(keys)
	local out = array({})
	for _, k in ipairs(keys or {}) do
		table.insert(out, tostring(k))
	end
	return out
end

local function make_store_cmds(prefix_op, base_args)
	local function with_base(args)
		if base_args then
			for k, v in pairs(base_args) do
				args[k] = v
			end
		end
		return args
	end
	return {
		get = function(key)
			return command(prefix_op .. "_get", with_base({ key = tostring(key) }))
		end,
		get_many = function(keys)
			return command(prefix_op .. "_get_many", with_base({ keys = keys_list(keys) }))
		end,
		list = function(prefix, opts)
			return command(prefix_op .. "_list", list_args(prefix, opts, with_base({})))
		end,
		search = function(prefix, query, opts)
			return command(prefix_op .. "_search", search_args(prefix, query, opts, with_base({})))
		end,
		put = function(key, value)
			return command(prefix_op .. "_put", with_base({ key = tostring(key), value = value }))
		end,
		delete = function(key)
			return command(prefix_op .. "_delete", with_base({ key = tostring(key) }))
		end,
		-- Writes that go in together, only while each key of `expect` still
		-- holds its value (`json.null`: the store has no such key, as a
		-- table holds no nil):
		-- answers true, or false and writes nothing. A hook that read, awaited
		-- and decided reads again and tries again on false.
		commit = function(spec)
			return command(prefix_op .. "_commit", with_base(commit_args(spec)))
		end,
	}
end

cmd.store = make_store_cmds("store")
cmd.app_store = make_store_cmds("app_store")

-- The plugin's store in the project with the id `project`, in a job of
-- a plugin with uses.chats.
function cmd.stores(project)
	return make_store_cmds("project_store", { project = tostring(project) })
end

-- The ids of the projects the plugin keeps a store in.
function cmd.projects()
	return command("project_stores")
end

local function search_query_args(text, opts, extra)
	local args = extra or {}
	args.query = tostring(text or "")
	if type(opts) == "table" then
		if opts.limit ~= nil then
			args.limit = math.floor(tonumber(opts.limit) or 20)
		end
		if opts.namespace ~= nil then
			args.namespace = tostring(opts.namespace)
		end
		if type(opts.fields) == "table" then
			local list = array({})
			for _, f in ipairs(opts.fields) do
				table.insert(list, tostring(f))
			end
			args.fields = list
		end
		if type(opts.filter) == "table" then
			args.filter = opts.filter
		end
	end
	return args
end

local function make_search_cmds(prefix_op, base_args)
	local function with_base(args)
		if base_args then
			for k, v in pairs(base_args) do
				args[k] = v
			end
		end
		return args
	end
	return {
		upsert = function(id, fields, opts)
			local args = with_base({ id = tostring(id), fields = fields })
			if type(opts) == "table" and opts.namespace ~= nil then
				args.namespace = tostring(opts.namespace)
			end
			return command(prefix_op .. "_upsert", args)
		end,
		delete = function(id, opts)
			local args = with_base({ id = tostring(id) })
			if type(opts) == "table" and opts.namespace ~= nil then
				args.namespace = tostring(opts.namespace)
			end
			return command(prefix_op .. "_delete", args)
		end,
		clear = function(opts)
			local args = with_base({})
			if type(opts) == "string" then
				args.namespace = opts
			elseif type(opts) == "table" and opts.namespace ~= nil then
				args.namespace = tostring(opts.namespace)
			end
			return command(prefix_op .. "_clear", args)
		end,
		reindex = function(docs, opts)
			local list = array({})
			for _, doc in ipairs(docs or {}) do
				table.insert(list, { id = tostring(doc.id), fields = doc.fields })
			end
			local args = with_base({ docs = list })
			if type(opts) == "table" and opts.namespace ~= nil then
				args.namespace = tostring(opts.namespace)
			end
			return command(prefix_op .. "_reindex", args)
		end,
		query = function(text, opts)
			return command(prefix_op .. "_query", search_query_args(text, opts, with_base({})))
		end,
	}
end

cmd.search = make_search_cmds("search")
cmd.app_search = make_search_cmds("app_search")

-- The plugin's search index in the project with the id `project`, in a job of
-- a plugin with uses.chats and uses.search.
function cmd.searches(project)
	return make_search_cmds("project_search", { project = tostring(project) })
end

cmd.files = {
	read = function(path, opts)
		opts = opts or {}
		return command("files_read", {
			path = tostring(path),
			bytes = opts.bytes == true,
			limit = opts.limit,
			offset = opts.offset,
			lossy = opts.lossy == true,
		})
	end,
	list = function(path)
		return command("files_list", { path = tostring(path) })
	end,
	count = function(path, opts)
		opts = opts or {}
		return command("files_count", {
			path = tostring(path),
			max_depth = opts.max_depth,
			max_dirs = opts.max_dirs,
			max_files = opts.max_files,
		})
	end,
	image = function(path)
		return command("files_image", { path = tostring(path) })
	end,
	frontmatter = function(path)
		return command("files_frontmatter", { path = tostring(path) })
	end,
	roots = function()
		return command("files_roots")
	end,
	remote = function(path)
		return command("files_remote", { path = tostring(path) })
	end,
	repositories = function()
		return command("files_repositories")
	end,
	repository = function(name)
		return command("files_repository", { name = tostring(name) })
	end,
	write = function(path, text)
		return command("files_write", { path = tostring(path), text = tostring(text) })
	end,
	remove = function(path)
		return command("files_remove", { path = tostring(path) })
	end,
	rename = function(from, to)
		return command("files_rename", { path = tostring(from), to = tostring(to) })
	end,
	mkdir = function(path)
		return command("files_mkdir", { path = tostring(path) })
	end,
}

cmd.blobs = {
	put_file = function(path)
		return command("blobs_put", { path = tostring(path) })
	end,
	-- The kept blob `blob` out to a file at `path` in a folder it writes,
	-- or beside it as `name (2).ext` when that is taken: where it went.
	save = function(blob, path)
		return command("blobs_save", { blob = blob, path = tostring(path) })
	end,
}

local function time_local(at)
	return command("time_local", { at = math.floor(tonumber(at) or 0) })
end

cmd.time = {
	["local"] = time_local,
	format = time_local,
	parse = function(text)
		return command("time_parse", { text = tostring(text) })
	end,
	duration = function(text)
		return command("time_duration", { text = tostring(text) })
	end,
}

cmd.secrets = {
	has = function(name)
		return command("secret_has", { name = tostring(name) })
	end,
	forget = function(name)
		return command("secret_forget", { name = tostring(name) })
	end,
}

cmd.http = {
	request = function(request)
		return command("http", request)
	end,
}

-- The decider: `ask` answers with `(answers, cost)`, the answers by question.
cmd.decide = {
	ask = function(request)
		return command("decide", { fn = "ask", request = request })
	end,
}

function cmd.transcript(opts)
	return command("transcript", opts)
end

function cmd.notice(notice)
	return command("desktop_notice", {
		title = tostring(notice.title),
		body = if notice.body == nil then "" else tostring(notice.body),
	})
end

cmd.chats = {
	wake = function(run, text)
		return command("chat_wake", { run = tostring(run), text = tostring(text) })
	end,
	start = function(chat)
		return command("chat_start", {
			-- A project's id, and one of its repositories by name: the
			-- hook's own project and its home without them.
			project = chat.project and tostring(chat.project) or nil,
			repo = chat.repo and tostring(chat.repo) or nil,
			text = tostring(chat.text),
			-- The issue the chat works on (ADR 0075): a new one without.
			issue = chat.issue and tostring(chat.issue) or nil,
		})
	end,
	steer = function(chat)
		return command("chat_steer", {
			run = tostring(chat.run),
			text = tostring(chat.text),
		})
	end,
}

-- Autonomous-agent runtime control bridge (`uses.agents`, ADR 0071).
cmd.agents = {
	overview = function()
		return command("agents_overview", {})
	end,
	notify = function(args)
		return command("agents_notify", {
			agent = args.agent and tostring(args.agent) or nil,
			text = tostring(args.text),
		})
	end,
	asked = function(args)
		return command("agents_asked", {
			agent = args.agent and tostring(args.agent) or nil,
			question = tostring(args.question),
		})
	end,
	ask = function(args)
		return command("agents_ask", {
			agent = args.agent and tostring(args.agent) or nil,
			question = tostring(args.question),
			choices = args.choices or array({}),
		})
	end,
	waiting = function(args)
		return command("agents_waiting", {
			agent = args and args.agent and tostring(args.agent) or nil,
		})
	end,
	hops_of = function(input)
		return command("agents_hops_of", {
			input = tostring(input or ""),
		})
	end,
	send = function(args)
		return command("agents_send", {
			from = args.from and tostring(args.from) or nil,
			to = tostring(args.to),
			text = tostring(args.text),
			hops = math.floor(tonumber(args.hops) or 1),
		})
	end,
	schedule = function(args)
		return command("agents_schedule", {
			agent = args.agent and tostring(args.agent) or nil,
			plan = args.plan or args,
		})
	end,
	scheduled = function(args)
		return command("agents_scheduled", {
			agent = args and args.agent and tostring(args.agent) or nil,
		})
	end,
	unschedule = function(args)
		return command("agents_unschedule", {
			agent = args.agent and tostring(args.agent) or nil,
			name = tostring(args.name),
		})
	end,
	act = function(action)
		return command("agents_act", {
			action = action,
		})
	end,
}

-- Asks the person to allow a tool's action (`{ title, text? }`), awaiting
-- `{ allowed = bool, reason = string }` (ADR 0067).
function cmd.allow(ask)
	return command("allow", {
		title = tostring(ask.title),
		text = ask.text and tostring(ask.text) or "",
	})
end

-- Asks the person a form of 1..4 questions from a tool (`{ questions }`),
-- awaiting `{ answers = { ... } }` or `{ declined = true }` (ADR 0067).
function cmd.ask(form)
	return command("ask", {
		questions = form.questions or array({}),
	})
end

-- Delivers the person's answer to a waiting `cmd.ask` call from an action:
-- `{ call, answers? }` or `{ call, declined = true }` (ADR 0067).
function cmd.answer(answer)
	return command("answer", {
		call = tostring(answer.call),
		answers = answer.answers or json.null,
		declined = answer.declined == true,
	})
end

-- Asks the interface to carry out a host/own UI action (`composer`, `send`,
-- `steer`, `start`, `alert`, `copy`, `open`, `setup_done`, `details`, etc.)
-- validated against the plugin's declared capabilities (ADR 0067).
function cmd.interface(action, args)
	return command("interface", {
		action = tostring(action),
		args = args or {},
	})
end

-- A host tool `uses.tools` names, with its args: carried under its own
-- `tool_call` op so tool names never collide with built-in host ops (ADR 0067).
function cmd.tool(name, args)
	if type(name) ~= "string" or name == "" then
		error("`heiko.cmd.tool` takes a non-empty tool name", 2)
	end
	return command("tool_call", { name = name, args = args })
end

-- The model: one answer, or with `tools`, rounds in which it calls the
-- plugin's own tools, each called in the awaiting hook, until it calls
-- none of `wait_for` (every tool unless said) or `rounds` (4) are done.
function cmd.infer(request)
	return command("infer", request)
end

-- An answer's values, JSON's null as nil: a key the store does not have
-- reads as nil.
local function unpack_values(values)
	values = values or {}
	local out = {}
	local n = 0
	for i, value in pairs(values) do
		if type(i) == "number" then
			n = math.max(n, i)
			out[i] = if value == json.null then nil else value
		end
	end
	return table.unpack(out, 1, n)
end

-- The model answers in an envelope, `{ ok, value, error }`: an await
-- gives its value, or raises its error, as every other command's.
local ENVELOPED = { infer = true, infer_turn = true }

local function unwrap(values)
	local envelope = unpack_values(values)
	if type(envelope) ~= "table" then
		return envelope
	end
	if envelope.ok == false then
		error(envelope.error or "the model gave no answer", 0)
	end
	if envelope.value == json.null then
		return nil
	end
	return envelope.value
end

-- What awaiting needs to know of the step it runs in.
local current = nil

local AWAIT = {}

-- The answer to `command`, once the host gives it: the values it
-- answers with, or an error when it failed. Only a hook may await, and
-- not in a coroutine of its own, which would take the yield as its own.
function heiko.await(c)
	if type(c) ~= "table" or type(c.op) ~= "string" then
		error("heiko.await takes a command, from heiko.cmd", 2)
	end
	if current == nil or coroutine.running() ~= current.thread then
		error("heiko.await is for a hook, not a view nor a coroutine of its own", 2)
	end
	if c.op == "infer" and c.args.tools ~= nil then
		return heiko._infer_with_tools(c.args)
	end
	local answer = coroutine.yield(AWAIT, c)
	-- The command's own message, with no place in the plugin's source:
	-- it is the host's, and a model may read it.
	if answer.ok == false then
		error(answer.error, 0)
	end
	if ENVELOPED[c.op] then
		return unwrap(answer.values)
	end
	return unpack_values(answer.values)
end

-- Awaits `command` under `pcall`: returns `(true, ...values)` on success,
-- or `(false, error_message)` when the command fails.
function heiko.try(c)
	local results = table.pack(pcall(heiko.await, c))
	if results[1] then
		return table.unpack(results, 1, results.n)
	end
	return false, tostring(results[2])
end

-- Every command's answer, in order, as `{ ok, values, error }` each: they
-- are carried out at once.
function heiko.all(commands)
	if current == nil or coroutine.running() ~= current.thread then
		error("heiko.all is for a hook", 2)
	end
	local answers = coroutine.yield(AWAIT, { op = "all", args = array(commands) })
	if answers.ok == false then
		error(answers.error, 0)
	end
	-- `all` answers with one value, the list of answers.
	return answers.values[1]
end

-- Carries `command` out after the step, needing no answer.
function heiko.give(c)
	if type(c) ~= "table" or type(c.op) ~= "string" then
		error("heiko.give takes a command, from heiko.cmd", 2)
	end
	if current == nil then
		error("heiko.give is for a hook", 2)
	end
	table.insert(current.given, c)
end

-- A line in the plugin's log.
function heiko.log(text)
	if current == nil then
		error("heiko.log is for a hook", 2)
	end
	table.insert(current.logs, tostring(text))
end

-- `infer{ tools }` on commands: each round awaits the model, and each
-- tool it calls runs here, in the hook that awaits it.
function heiko._infer_with_tools(args)
	local own = heiko._spec and heiko._spec.tools or {}
	local offered = array({})
	local named = {}
	for _, entry in ipairs(args.tools) do
		local name, tool = entry, own[entry]
		if type(entry) == "table" then
			name, tool = entry.name, entry
		end
		if type(tool) ~= "table" or type(tool.call) ~= "function" or type(name) ~= "string" then
			error("infer offers only the plugin's own tools: it has no `" .. tostring(name) .. "`", 3)
		end
		named[name] = tool
		table.insert(offered, {
			name = name,
			description = tool.description or "",
			parameters = tool.parameters or { type = "object", properties = {} },
		})
	end
	local waits = {}
	for _, entry in ipairs(args.wait_for or args.tools) do
		waits[type(entry) == "table" and entry.name or entry] = true
	end
	local request = {}
	for key, value in pairs(args) do
		if key ~= "tools" and key ~= "wait_for" and key ~= "rounds" then
			request[key] = value
		end
	end
	request.tools = offered
	request.turns = array({})
	local calls = array({})
	local text = ""
	for _ = 1, args.rounds or 4 do
		local answer = coroutine.yield(AWAIT, command("infer_turn", request))
		if answer.ok == false then
			error(answer.error, 0)
		end
		local turn_answer = unwrap(answer.values)
		text = turn_answer.text or ""
		local asked = turn_answer.calls or {}
		if #asked == 0 then
			break
		end
		local turn = { message = turn_answer.message, results = array({}) }
		local waited = false
		for _, call in ipairs(asked) do
			local tool = named[call.name]
			local ok, value
			if tool == nil then
				ok, value = false, "no tool named " .. tostring(call.name)
			else
				ok, value = pcall(tool.call, call.args or {}, current.model, current.env)
				if not ok then
					value = tostring(value)
				end
			end
			if waits[call.name] then
				waited = true
			end
			table.insert(calls, { name = call.name, args = call.args or {}, ok = ok })
			table.insert(turn.results, { id = call.id, name = call.name, text = tool_text(value), ok = ok })
		end
		table.insert(request.turns, turn)
		if not waited then
			break
		end
	end
	return text, calls
end

-- The plugin's hook at `path` (keys from the plugin's table), or nil.
local function hook_at(plugin, path)
	local at = plugin
	for _, key in ipairs(path) do
		if type(at) ~= "table" then
			return nil
		end
		at = at[key]
	end
	return at
end

-- An actor (ADR 0056): a plugin's model and its hooks under way, taking
-- one message a step. `deliver(msg)` takes:
--
-- - `{ kind = "call", id, path, input, env }`: starts the hook at `path`
--   with `(input, model, env)`;
-- - `{ kind = "answer", id, ok, values, error }`: the answer to what the
--   hook `id` awaits;
-- - `{ kind = "cancel", id, why }`: ends the hook `id`, its await
--   raising `why`.
--
-- It gives what the step did: `model`, `changed`, `ended` (by hook id,
-- `{ value }` or `{ error }`), `waits` (by hook id, the command it now
-- awaits), `given` (commands needing no answer, in order) and `logs`.
-- A step that fails keeps none of what it changed of the model.
-- Validates and deep-copies plain data in memory (no JSON encoding).
-- Rejects functions, threads, arbitrary userdata, cycles, non-finite numbers,
-- and tables with unsupported or mixed string/integer keys.
local function clone_data(value, seen)
	if value == nil or value == json.null then
		return value
	end
	local kind = type(value)
	if kind == "boolean" or kind == "string" then
		return value
	end
	if kind == "number" then
		if value ~= value or value == math.huge or value == -math.huge then
			error("non-finite number in model", 0)
		end
		return value
	end
	if kind ~= "table" then
		error("unsupported value type in model: " .. kind, 0)
	end
	if seen[value] then
		error("cycle in model", 0)
	end
	seen[value] = true
	local copy = {}
	local has_string = false
	local has_number = false
	local count = 0
	local max_index = 0
	for key, item in pairs(value) do
		local key_kind = type(key)
		if key_kind == "string" then
			has_string = true
		elseif key_kind == "number" and key >= 1 and math.floor(key) == key then
			has_number = true
			count += 1
			if key > max_index then
				max_index = key
			end
		else
			seen[value] = nil
			error("unsupported table key in model: " .. key_kind, 0)
		end
		if has_string and has_number then
			seen[value] = nil
			error("mixed string and integer keys in model", 0)
		end
		copy[key] = clone_data(item, seen)
	end
	seen[value] = nil
	if has_number and max_index ~= count then
		error("sparse array in model", 0)
	end
	if getmetatable(value) ~= nil then
		return array(copy)
	end
	return copy
end

-- Deep equality over plain data tables in memory (preserving empty array vs object).
local function same_data(a, b)
	if a == b then
		return true
	end
	if type(a) ~= "table" or type(b) ~= "table" then
		return false
	end
	if (getmetatable(a) ~= nil) ~= (getmetatable(b) ~= nil) then
		return false
	end
	for key, item in pairs(a) do
		if not same_data(item, b[key]) then
			return false
		end
	end
	for key in pairs(b) do
		if a[key] == nil then
			return false
		end
	end
	return true
end

function heiko._actor(plugin, model)
	local actor = { model = model or {}, under_way = {}, _rollback = nil }
	-- The model as it was, in place: hooks under way hold this table.
	local function restore_in_place(snapshot)
		table.clear(actor.model)
		for key, value in pairs(snapshot) do
			actor.model[key] = value
		end
	end
	local function run_step(id, thread, env, ...)
		local before = clone_data(actor.model, {})
		actor._rollback = before
		local step = { thread = thread, given = array({}), logs = array({}), model = actor.model, env = env }
		local was = current
		current = step
		local results = table.pack(coroutine.resume(thread, ...))
		current = was
		local out = {
			ended = {},
			waits = {},
			given = step.given,
			logs = step.logs,
		}
		if not results[1] then
			-- The step failed: its changes to the model go, and the hook ends.
			restore_in_place(before)
			actor.under_way[id] = nil
			out.ended[id] = { error = tostring(results[2]) }
			out.given = array({})
		elseif coroutine.status(thread) == "dead" then
			actor.under_way[id] = nil
			local value = results[2]
			if value == nil then
				value = json.null
			end
			out.ended[id] = { value = value }
		elseif results[2] == AWAIT then
			actor.under_way[id] = { thread = thread, env = env, waits = results[3] }
			out.waits[id] = results[3]
		else
			-- It yielded something else: a coroutine.yield of its own.
			restore_in_place(before)
			actor.under_way[id] = nil
			out.ended[id] = { error = "a hook yields only through heiko.await" }
			out.given = array({})
		end
		local ok_after, after = pcall(clone_data, actor.model, {})
		if not ok_after then
			restore_in_place(before)
			actor.under_way[id] = nil
			out.waits[id] = nil
			out.ended[id] = { error = "model is not plain data: " .. tostring(after) }
			out.given = array({})
			after = before
		end
		actor._rollback = nil
		out.model = actor.model
		out.changed = not same_data(before, after)
		return out
	end
	function actor.rollback(drop_id)
		current = nil
		if drop_id ~= nil then
			actor.under_way[drop_id] = nil
		end
		if actor._rollback ~= nil then
			restore_in_place(actor._rollback)
			actor._rollback = nil
		end
	end
	function actor.restore(model, drop_id)
		current = nil
		actor._rollback = nil
		if drop_id ~= nil then
			actor.under_way[drop_id] = nil
		end
		table.clear(actor.model)
		if type(model) == "table" then
			for key, value in pairs(model) do
				actor.model[key] = value
			end
		end
	end
	function actor.deliver(msg)
		if msg.kind == "call" then
			if actor.under_way[msg.id] ~= nil then
				error("hook " .. tostring(msg.id) .. " is under way already")
			end
			-- The harness gives the hook itself; the host, its path.
			local hook = msg.hook or hook_at(plugin, msg.path or {})
			if type(hook) ~= "function" then
				return {
					model = actor.model,
					changed = false,
					ended = { [msg.id] = { value = json.null } },
					waits = {},
					given = array({}),
					logs = array({}),
				}
			end
			local thread = coroutine.create(function(input, env)
				return hook(input, actor.model, env)
			end)
			return run_step(msg.id, thread, msg.env or {}, msg.input, msg.env or {})
		elseif msg.kind == "answer" or msg.kind == "cancel" then
			local way = actor.under_way[msg.id]
			if way == nil then
				error("no hook " .. tostring(msg.id) .. " awaits")
			end
			local answer = msg
			if msg.kind == "cancel" then
				answer = { ok = false, error = tostring(msg.why or "cancelled") }
			end
			return run_step(msg.id, way.thread, way.env, answer)
		end
		error("no message kind " .. tostring(msg.kind))
	end
	-- The hooks under way, by id, and what each awaits.
	function actor.waiting()
		local out = {}
		for id, way in pairs(actor.under_way) do
			out[id] = way.waits
		end
		return out
	end
	-- What `view` (or another drawing at `path`) draws from a frozen copy
	-- of the model: drawing waits on nothing.
	function actor.draw(path, input, env)
		return actor.draw_with(hook_at(plugin, path), input, env)
	end
	-- `draw`, of the function `hook`: `view(model, env)`, or with an
	-- input, `hook(input, model, env)`.
	function actor.draw_with(hook, input, env)
		if type(hook) ~= "function" then
			return json.null
		end
		-- A copy of plain tables, frozen. A list read back from JSON has the
		-- host's mark, which `table.freeze` refuses: its copy keeps the
		-- mark and stays unfrozen (a copy all the same, so the model is
		-- safe), so an empty list a view hands back is still `[]`.
		local function freeze(value)
			if type(value) ~= "table" then
				return value
			end
			local copy = {}
			for key, item in pairs(value) do
				copy[key] = freeze(item)
			end
			if getmetatable(value) ~= nil then
				return array(copy)
			end
			return table.freeze(copy)
		end
		local frozen = actor.model
		if input == nil then
			return hook(freeze(frozen), env or {})
		end
		return hook(input, freeze(frozen), env or {})
	end
	return actor
end

end
