-- The test harness every Luau plugin's and agent's tests run with
-- (ADR 0027, ADR 0049): cases, fake runs, generators, properties and
-- machines, as `heiko.test`. Apart from `heiko`, which every hook loads, so
-- that one stays small.

local heiko = require("heiko")

-- Tests: `tests/*.luau` files of cases, each run against a fake run.
local test = {}
heiko.test = test
local cases = array({})

-- A case: its name and what it checks.
function test.case(name, check)
	table.insert(cases, { name = tostring(name), check = check })
end

-- Fixtures (ADR 0053): the value `make` returns, which the host holds to
-- `fixtures/<name>.json` and `heiko-plugin test --bless` writes.
local fixtures = array({})

function test.fixture(name, make)
	table.insert(fixtures, { name = tostring(name), make = make })
end

-- Loops (ADR 0053): the host runs `spec`, data, as a real agent loop, and
-- gives `check` what the run came to. The spec and the run's fields are
-- heiko-luau-plugins-host's `looping` module's: `prompt`, `steer`, `model`
-- (the turns), `settings`, `reasoning`, `clock`, `retry`, `plugins`,
-- `files`, `tools`, `decide` and `then` (forks, resumes, idle compaction);
-- `results`, `outcome`, `state`, `rewrites`, `logs`, `charged`,
-- `record`, `transcript`, `archive`, `forks`, `requests`, `most_at_once`,
-- `decide`, `workspace` and `blobs`.
local loops = array({})

function test.loop(name, spec, check)
	table.insert(loops, { name = tostring(name), spec = spec, check = check })
end

-- Screen tests: the host boots a headless Rune runner and passes an
-- `app` driver into `check(app)` for clicks, keystrokes, HostUpdates, and
-- desktop/phone layout checks.
local screens = array({})

function test.screen(name, check)
	table.insert(screens, { name = tostring(name), check = check })
end

-- A workspace file of a loop's `spec.files`: a PNG of `width`×`height`,
-- or bytes given in base64.
function test.png(width, height)
	return { png = { width = width, height = height } }
end

function test.bytes(base64)
	return { base64 = base64 }
end

local same = heiko.values.same

local function shown(value)
	if type(value) == "table" then
		return json.encode(value)
	end
	return tostring(value)
end

-- Fails the case unless `got` and `want` are the same, tables compared
-- by what they hold.
function test.equal(got, want, what)
	if not heiko.values.same_entries(got, want) then
		error((what and (what .. ": ") or "") .. "expected " .. shown(want) .. ", got " .. shown(got), 2)
	end
end

-- Fails the case unless `haystack` is a string containing plain `needle`.
function test.contains(haystack, needle, what)
	needle = tostring(needle)
	if type(haystack) ~= "string" or string.find(haystack, needle, 1, true) == nil then
		error(
			(what and (what .. ": ") or "") .. "expected " .. shown(haystack) .. " to contain " .. shown(needle),
			2
		)
	end
end

-- Fails the case unless `text` starts with plain `prefix`.
function test.starts_with(text, prefix, what)
	prefix = tostring(prefix)
	if type(text) ~= "string" or not heiko.text.starts_with(text, prefix) then
		error(
			(what and (what .. ": ") or "") .. "expected " .. shown(text) .. " to start with " .. shown(prefix),
			2
		)
	end
end

-- Fails the case unless `text` ends with plain `suffix`.
function test.ends_with(text, suffix, what)
	suffix = tostring(suffix)
	if type(text) ~= "string" or not heiko.text.ends_with(text, suffix) then
		error(
			(what and (what .. ": ") or "") .. "expected " .. shown(text) .. " to end with " .. shown(suffix),
			2
		)
	end
end

-- Fails the case unless `fn()` raises an error (optionally containing plain
-- substring `pattern`), returning the error message.
function test.errors(fn, pattern, what)
	local ok, err = pcall(fn)
	if ok then
		error((what and (what .. ": ") or "") .. "expected an error, but succeeded", 2)
	end
	local msg = tostring(err)
	if pattern ~= nil and string.find(msg, tostring(pattern), 1, true) == nil then
		error(
			(what and (what .. ": ") or "")
				.. "expected error containing "
				.. shown(tostring(pattern))
				.. ", got "
				.. shown(msg),
			2
		)
	end
	return msg
end

-- View-tree inspection helpers for testing `view()`, `pages`, and `step`.
local test_ui = {}
test.ui = test_ui

local function walk_ui(node, visit)
	if type(node) ~= "table" then
		return
	end
	if type(node.piece) == "string" then
		visit(node)
	end
	for _, list_key in ipairs({ "children", "items", "meta", "actions", "lead", "trailing" }) do
		if type(node[list_key]) == "table" then
			for _, child in ipairs(node[list_key]) do
				walk_ui(child, visit)
			end
		end
	end
	if type(node.tabs) == "table" then
		for _, tab in ipairs(node.tabs) do
			if type(tab) == "table" and type(tab.children) == "table" then
				for _, child in ipairs(tab.children) do
					walk_ui(child, visit)
				end
			end
		end
	end
	if type(node.columns) == "table" then
		for _, col in ipairs(node.columns) do
			if type(col) == "table" and type(col.cards) == "table" then
				for _, card in ipairs(col.cards) do
					if type(card) == "table" and type(card.children) == "table" then
						for _, child in ipairs(card.children) do
							walk_ui(child, visit)
						end
					end
				end
			end
		end
	end
	if node.piece == "table" and type(node.rows) == "table" then
		for _, row in ipairs(node.rows) do
			if type(row) == "table" then
				for _, cell in ipairs(row) do
					walk_ui(cell, visit)
				end
			end
		end
	end
end

-- Walks every UI piece in `tree` in pre-order, calling `visit(node)`.
function test_ui.walk(tree, visit)
	walk_ui(tree, visit)
end

-- Returns an array of UI pieces in `tree` whose `piece` matches `kind`
-- (or every piece when `kind == nil`), optionally filtered by `match`
-- (a string matched against `label`/`text`/`title`, or a predicate function).
function test_ui.find(tree, kind, match)
	local out = array({})
	walk_ui(tree, function(node)
		if kind ~= nil and node.piece ~= kind then
			return
		end
		if match ~= nil then
			if type(match) == "function" then
				if not match(node) then
					return
				end
			else
				local needle = tostring(match)
				if node.label ~= needle and node.text ~= needle and node.title ~= needle then
					return
				end
			end
		end
		table.insert(out, node)
	end)
	return out
end

-- Returns an array of all non-empty visible strings in `tree`.
function test_ui.texts(tree)
	local out = array({})
	local function add(v)
		if type(v) == "string" and v ~= "" then
			table.insert(out, v)
		end
	end
	walk_ui(tree, function(node)
		add(node.text)
		add(node.label)
		add(node.title)
		add(node.subtitle)
		add(node.detail)
		add(node.placeholder)
		-- What the rows of the project's screens show.
		for _, key in ipairs({ "name", "checks", "example", "command", "pill", "links", "age", "tool", "subject", "receipt" }) do
			add(node[key])
		end
		if node.piece == "rows" and type(node.rows) == "table" then
			for _, row in ipairs(node.rows) do
				if type(row) == "table" then
					add(row.key)
					add(row.value)
				end
			end
		elseif node.piece == "table" and type(node.head) == "table" then
			for _, h in ipairs(node.head) do
				add(h)
			end
		elseif node.piece == "tabs" and type(node.tabs) == "table" then
			for _, tab in ipairs(node.tabs) do
				if type(tab) == "table" then
					add(tab.label)
				end
			end
		end
	end)
	return out
end

-- Returns true if any visible string in `tree` contains plain `needle`.
function test_ui.has_text(tree, needle)
	needle = tostring(needle)
	for _, s in ipairs(test_ui.texts(tree)) do
		if string.find(s, needle, 1, true) ~= nil then
			return true
		end
	end
	return false
end

-- The plugin the tests are of: the test script hands it over, since a
-- module may only require what it declares.
function test.load()
	return test._plugin or error("no plugin under test", 2)
end

local DAYS = { "Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday" }

-- The weekday of an ISO date (`2026-10-09...`), by Sakamoto's method.
local function weekday(iso)
	local y, m, d = string.match(iso, "^(%d+)-(%d+)-(%d+)")
	y, m, d = tonumber(y), tonumber(m), tonumber(d)
	if not y then
		error("not an ISO date: " .. tostring(iso), 3)
	end
	local t = { 0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4 }
	if m < 3 then
		y = y - 1
	end
	local w = (y + y // 4 - y // 100 + y // 400 + t[m] + d) % 7
	return DAYS[w + 1]
end

-- Seconds since 1970 of an ISO time.
local function unix_of(iso)
	return rfc3339.parse(iso)
end

-- `unix` as `YYYY-MM-DD HH:MM` at `offset` seconds from UTC.
local function local_of(unix, offset)
	return rfc3339.format_local(unix, offset)
end

-- `YYYY-MM-DD HH:MM` at `offset` seconds from UTC, in seconds since
-- 1970; nil when it is no such time.
local function parse_local(text, offset)
	return rfc3339.parse_local(text, offset)
end

-- A number, then `s`, `m`, `h` or `d`, in seconds; nil when it is none.
local duration_of = heiko.time.parse_duration

-- `commit` on the table `store`, as the host's store does it: every
-- write, only while every expected key holds its value.
local function commit_on(store, args)
	for key, value in pairs(args.expect or {}) do
		local now = store[key]
		if now == nil then
			now = json.null
		end
		if not same(now, value) then
			return false
		end
	end
	for key, value in pairs(args.put or {}) do
		store[key] = json.decode(json.encode(value))
	end
	for _, key in ipairs(args.delete or {}) do
		store[key] = nil
	end
	return true
end

local deep_copy = heiko.values.copy

local function merge_settings(defaults, given)
	if given == nil then
		return deep_copy(defaults)
	end
	if
		type(defaults) == "table"
		and type(given) == "table"
		and not heiko.values.is_array(defaults)
		and not heiko.values.is_array(given)
	then
		local out = deep_copy(defaults)
		for key, value in pairs(given) do
			out[key] = deep_copy(value)
		end
		return out
	end
	return deep_copy(given)
end

-- A fake run: `spec` may give `now` (an ISO date), `id`, `kind`,
-- `project` (the id of the run's project, "test" by default, with
-- `project_name`, what the switcher calls it, the id by default),
-- `run_repos` (the repositories the run works in, its home first, as
-- `env.run.repos`: `{ id, name, path }` each, by default the one
-- repository `{ id = "test", name = "test", path = "/test" }`),
-- `project_repos` (all the project's repositories, as
-- `env.project.repos`; the run's by default),
-- `settings`, `state`, `store` (a table of keys, shared by the runs
-- given the same one), `tools` (a function or a value per tool name),
-- `transcript` (the messages `ctx.transcript()` gives), `models` (what
-- `ctx.models` lists), `decide` (what `ctx.decide` is: functions as the decider's),
-- `files` (what `ctx.files` reads, by path: text, or `{ text, size,
-- image = { mime, width, height } }`; a blob is its path),
-- `offset` (the host's seconds from UTC, 0 by default), `stores` (by
-- project id, what a job's `cmd.stores` reads; the run's own is under
-- its project's id, "test" by default)
-- and `wake` (what `ctx.chats.wake` answers: a value, or a function of
-- the run and the text; "started" by default). Its hooks are methods;
-- each keeps the state the last one left, and a hook that fails keeps
-- none of what it wrote to the stores. `run.woken` lists each wake, as
-- `{ run, text }`.
-- A remote's URL as the host's `ctx.files.remote` normalises it: the
-- host lowercased, then the path, with no scheme, user, port, `.git` or
-- trailing slash; a local path stays a path.
test.normalize_remote = heiko.files.normalize_remote

function test.run(spec)
	spec = spec or {}
	local plugin = test.load()
	local defaults = plugin.settings and plugin.settings.default or {}
	local now = spec.now or "2026-01-05T09:00:00Z"
	local fakes = {}
	local allowed_tools = {}
	for _, name in ipairs((plugin.uses and plugin.uses.tools) or {}) do
		allowed_tools[name] = true
	end
	fakes.tool_call = function(call)
		local name = type(call) == "table" and call.name or nil
		if type(name) ~= "string" or name == "" then
			error("`heiko.cmd.tool` takes a non-empty tool name", 0)
		end
		if not allowed_tools[name] then
			error("this plugin does not use `" .. name .. "`: add it to `uses.tools`", 0)
		end
		local fake = spec.tools and spec.tools[name]
		if fake == nil then
			error("this test's run gives no tool " .. name, 0)
		end
		if type(fake) == "function" then
			return fake(call.args)
		end
		return fake
	end
	if spec.measure ~= nil then
		fakes.measure = function(rewrite)
			if type(spec.measure) == "function" then
				return spec.measure(rewrite)
			end
			return spec.measure
		end
	end
	-- The decider, as `spec.decide` answers it: `{ fn, request }`, answered by the
	-- function `fn`, with the answer and its cost.
	if plugin.uses and plugin.uses.decide then
		fakes.decide = function(args)
			local f = spec.decide and spec.decide[args.fn]
			if f == nil then
				error("The decider is not available in this run", 0)
			end
			return f(args.request)
		end
	end
	-- The store, kept in the fake run: `spec.store` to start from.
	local kept = spec.store or {}
	local offset = spec.offset or 0
	fakes.time_local = function(args)
		return local_of(args.at, offset)
	end
	fakes.time_parse = function(args)
		return parse_local(args.text, offset) or json.null
	end
	fakes.time_duration = function(args)
		return duration_of(args.text) or json.null
	end
	-- The run's project, and the repositories it has there.
	local project = spec.project or "test"
	local function repos_of(given)
		local out = array({})
		for _, repo in ipairs(given) do
			local name = repo.name or repo.id
			table.insert(out, { id = repo.id or name, name = name, path = repo.path or ("/" .. name) })
		end
		return out
	end
	local run_repos = repos_of(spec.run_repos or { { id = "test", name = "test", path = "/test" } })
	local project_repos = spec.project_repos and repos_of(spec.project_repos) or run_repos
	-- Every project's store, the run's own among them, plus `.app` (`app_store`).
	local stores = spec.stores or {}
	stores[project] = kept
	local app_kept = spec.app_store or {}
	local woken = {}

	local function searchable_text(value)
		if type(value) == "table" and not heiko.values.is_array(value) and type(value.search) == "string" then
			return value.search
		end
		local parts = {}
		local function collect(v)
			local kind = type(v)
			if kind == "string" then
				if v ~= "" then
					table.insert(parts, v)
				end
			elseif kind == "number" then
				table.insert(parts, tostring(v))
			elseif kind == "table" and v ~= json.null then
				if heiko.values.is_array(v) then
					for _, item in ipairs(v) do
						collect(item)
					end
				else
					local ks = {}
					for k in pairs(v) do
						table.insert(ks, tostring(k))
					end
					table.sort(ks)
					for _, k in ipairs(ks) do
						collect(v[k])
					end
				end
			end
		end
		collect(value)
		return table.concat(parts, "\n")
	end

	local function search_tokens(text)
		local out = {}
		for _, w in ipairs(unicode.words(unicode.lowercase(text))) do
			if w ~= "" then
				table.insert(out, w)
			end
		end
		return out
	end

	local function list_on(target, args)
		local prefix = args.prefix or ""
		local from_k = args.from
		local to_k = args.to
		local reverse = args.reverse == true
		local limit = args.limit or 10000
		if limit <= 0 then
			return array({})
		end
		local keys = {}
		for key in pairs(target) do
			if string.sub(key, 1, #prefix) == prefix then
				if (from_k == nil or key >= from_k) and (to_k == nil or key < to_k) then
					table.insert(keys, key)
				end
			end
		end
		if reverse then
			table.sort(keys, function(a, b)
				return a > b
			end)
		else
			table.sort(keys)
		end
		local found = array({})
		for i = 1, math.min(#keys, limit) do
			local key = keys[i]
			table.insert(found, { key = key, value = deep_copy(target[key]) })
		end
		return found
	end

	local function get_many_on(target, args)
		local out = {}
		for _, key in ipairs(args.keys or {}) do
			local v = target[key]
			if v ~= nil then
				out[key] = deep_copy(v)
			end
		end
		return out
	end

	local function search_on(target, args)
		local prefix = args.prefix or ""
		local query = tostring(args.query or "")
		local regex_mode = args.regex == true
		local limit = math.clamp(math.floor(tonumber(args.limit) or 20), 0, 500)
		if regex_mode then
			local pat = "(?im)(?:" .. query .. ")"
			-- Validate pattern upfront even on empty store.
			local ok_pat, err_pat = pcall(regex.is_match, pat, "")
			if not ok_pat then
				error(tostring(err_pat), 0)
			end
			if limit == 0 or heiko.text.trim(query) == "" then
				return array({})
			end
			local keys = {}
			for key in pairs(target) do
				if string.sub(key, 1, #prefix) == prefix then
					table.insert(keys, key)
				end
			end
			table.sort(keys, function(a, b)
				return a > b
			end)
			local out = array({})
			for _, key in ipairs(keys) do
				if regex.is_match(pat, searchable_text(target[key])) then
					table.insert(out, { key = key, value = deep_copy(target[key]) })
					if #out >= limit then
						break
					end
				end
			end
			return out
		end
		if limit == 0 or heiko.text.trim(query) == "" then
			return array({})
		end
		local q_tokens = {}
		local seen_q = {}
		for _, t in ipairs(search_tokens(query)) do
			if not seen_q[t] then
				seen_q[t] = true
				table.insert(q_tokens, t)
			end
		end
		if #q_tokens == 0 then
			local needle = unicode.lowercase(heiko.text.trim(query))
			local keys = {}
			for key in pairs(target) do
				if string.sub(key, 1, #prefix) == prefix then
					table.insert(keys, key)
				end
			end
			table.sort(keys, function(a, b)
				return a > b
			end)
			local out = array({})
			for _, key in ipairs(keys) do
				if string.find(unicode.lowercase(searchable_text(target[key])), needle, 1, true) ~= nil then
					table.insert(out, { key = key, value = deep_copy(target[key]) })
					if #out >= limit then
						break
					end
				end
			end
			return out
		end
		-- BM25 scoring over matching keys.
		local docs = {}
		local df = {}
		local total_len = 0
		for key, val in pairs(target) do
			if string.sub(key, 1, #prefix) == prefix then
				local toks = search_tokens(searchable_text(val))
				local tf = {}
				for _, t in ipairs(toks) do
					tf[t] = (tf[t] or 0) + 1
				end
				for t in pairs(tf) do
					df[t] = (df[t] or 0) + 1
				end
				total_len += #toks
				table.insert(docs, { key = key, value = val, len = #toks, tf = tf })
			end
		end
		local n_docs = #docs
		if n_docs == 0 then
			return array({})
		end
		local avgdl = math.max(1, total_len / n_docs)
		local scored = {}
		for _, d in ipairs(docs) do
			local score = 0
			for _, qt in ipairs(q_tokens) do
				local freq = d.tf[qt] or 0
				if freq > 0 then
					local doc_f = df[qt] or 0
					local idf = math.log(1 + (n_docs - doc_f + 0.5) / (doc_f + 0.5))
					score += idf * (freq * 2.2) / (freq + 1.2 * (1 - 0.75 + 0.75 * (d.len / avgdl)))
				end
			end
			if score > 0 then
				table.insert(scored, { key = d.key, value = d.value, score = score })
			end
		end
		table.sort(scored, function(a, b)
			if a.score ~= b.score then
				return a.score > b.score
			end
			return a.key > b.key
		end)
		local out = array({})
		for i = 1, math.min(#scored, limit) do
			local item = scored[i]
			table.insert(out, { key = item.key, value = deep_copy(item.value), score = item.score })
		end
		return out
	end

	local function install_store_fakes(prefix_op, get_target, wrapper)
		local wrap = wrapper or function(fn)
			return fn
		end
		fakes[prefix_op .. "_get"] = wrap(function(args)
			local value = get_target(args)[args.key]
			if value == nil then
				return json.null
			end
			return deep_copy(value)
		end)
		fakes[prefix_op .. "_get_many"] = wrap(function(args)
			return get_many_on(get_target(args), args)
		end)
		fakes[prefix_op .. "_put"] = wrap(function(args)
			get_target(args)[args.key] = deep_copy(args.value)
		end)
		fakes[prefix_op .. "_delete"] = wrap(function(args)
			get_target(args)[args.key] = nil
		end)
		fakes[prefix_op .. "_commit"] = wrap(function(args)
			return commit_on(get_target(args), args)
		end)
		fakes[prefix_op .. "_list"] = wrap(function(args)
			return list_on(get_target(args), args)
		end)
		fakes[prefix_op .. "_search"] = wrap(function(args)
			return search_on(get_target(args), args)
		end)
	end

	if plugin.uses and plugin.uses.store then
		-- Values go in and come out as copies, as the host's JSON does: a
		-- table read and then changed is not what the store keeps.
		install_store_fakes("store", function()
			return kept
		end)
		install_store_fakes("app_store", function()
			return app_kept
		end)
	end
	local search_prefix = spec.search_scope
	if type(search_prefix) ~= "string" or search_prefix == "" then
		test._next_search_run = (test._next_search_run or 0) + 1
		search_prefix = "run-" .. tostring(test._next_search_run)
	end
	local function install_search_fakes(prefix_op, get_scope, wrapper)
		local wrap = wrapper or function(fn)
			return fn
		end
		for _, op in ipairs({ "upsert", "delete", "clear", "reindex", "query" }) do
			fakes[prefix_op .. "_" .. op] = wrap(function(args)
				if tools == nil or tools.search == nil then
					error("search test host is not available", 0)
				end
				return tools.search({
					scope = get_scope(args),
					op = op,
					args = args or {},
				})
			end)
		end
	end
	if plugin.uses and plugin.uses.search then
		install_search_fakes("search", function()
			return search_prefix .. ":project:" .. tostring(spec.project or "default")
		end)
		install_search_fakes("app_search", function()
			return search_prefix .. ":app"
		end)
	end
	-- What a plugin with uses.network asks of the web: `spec.http`, a
	-- function of the request giving `{ status, json?, body? }`; `keep`
	-- takes its field out of `json` and sets the secret in `run.secrets`.
	-- `ctx.secrets` reads and empties `run.secrets`: `spec.secrets`, by
	-- name, whether each is set.
	local secrets = spec.secrets or {}
	local allowed_secrets = {}
	for _, name in ipairs((plugin.uses and plugin.uses.secrets) or {}) do
		allowed_secrets[name] = true
	end
	local has_network = plugin.uses and plugin.uses.network and #plugin.uses.network > 0
	if has_network then
		local allowed_hosts = {}
		for _, host in ipairs(plugin.uses.network) do
			allowed_hosts[host] = true
		end
		local function check_secret_markers(value)
			if type(value) ~= "table" then
				return
			end
			if type(value["$secret"]) == "string" then
				local sname = value["$secret"]
				if not allowed_secrets[sname] then
					error(
						"this plugin does not use the secret `"
							.. sname
							.. "`: add it to `uses.secrets`",
						0
					)
				end
				return
			end
			for k, v in pairs(value) do
				if k ~= "keep" then
					check_secret_markers(v)
				end
			end
		end
		local answer = spec.http
		fakes.http = function(request)
			if answer == nil then
				error("this test's run gives no `http`", 0)
			end
			if type(request) == "table" and type(request.url) == "string" then
				local host = string.match(request.url, "^https?://([^/:?#]+)")
				if host == nil or not allowed_hosts[host] then
					error(
						"this plugin does not reach `"
							.. tostring(host or "")
							.. "`: add it to `uses.network`",
						0
					)
				end
			end
			check_secret_markers(request)
			if
				type(request) == "table"
				and type(request.keep) == "table"
				and type(request.keep.secret) == "string"
				and not allowed_secrets[request.keep.secret]
			then
				error(
					"this plugin does not use the secret `"
						.. request.keep.secret
						.. "`: add it to `uses.secrets`",
					0
				)
			end
			local got = answer(request)
			if type(got) ~= "table" then
				error("`spec.http` answers a table", 0)
			end
			got = table.clone(got)
			got.status = got.status or 200
			got.kept = false
			if request.keep and type(got.json) == "table" then
				got.json = table.clone(got.json)
				local value = got.json[request.keep.from]
				if type(value) == "string" and value ~= "" then
					got.json[request.keep.from] = nil
					secrets[request.keep.secret] = true
					got.kept = true
					local hidden = "[secret " .. request.keep.secret .. "]"
					local function redact(text)
						local out = {}
						local from = 1
						while true do
							local s, e = string.find(text, value, from, true)
							if s == nil then
								table.insert(out, string.sub(text, from))
								break
							end
							table.insert(out, string.sub(text, from, s - 1))
							table.insert(out, hidden)
							from = e + 1
						end
						return table.concat(out)
					end
					if type(got.body) == "string" then
						got.body = redact(got.body)
					end
					if type(got.headers) == "table" then
						got.headers = table.clone(got.headers)
						for hk, hv in pairs(got.headers) do
							if type(hv) == "string" then
								got.headers[hk] = redact(hv)
							end
						end
					end
				end
			end
			return got
		end
		if next(allowed_secrets) ~= nil then
			local function check_secret(name)
				if not allowed_secrets[name] then
					error(
						"this plugin does not use the secret `"
							.. tostring(name)
							.. "`: add it to `uses.secrets`",
						0
					)
				end
			end
			fakes.secret_has = function(args)
				check_secret(args.name)
				return secrets[args.name] == true
			end
			fakes.secret_forget = function(args)
				check_secret(args.name)
				secrets[args.name] = nil
				return json.null
			end
		end
	end
	-- What the notify slot's `ctx.desktop.notice` shows: each notice in
	-- `run.notices`, `{ title, body }`, in order.
	local notices = array({})
	if plugin.notify then
		fakes.desktop_notice = function(args)
			table.insert(notices, { title = args.title, body = args.body or "" })
			return json.null
		end
	end
	-- What a tool reads with uses.files: `spec.files`, by path as the tool
	-- names it, each its text, or `{ text, image = { mime, width, height },
	-- modified }`, `modified` what a listing says of it (0 when not given).
	-- A blob is the file's path.
	local files = spec.files or {}
	local folders_made = {}
	if plugin.uses and plugin.uses.files then
		local function file(args)
			local found = files[args.path]
			if found == nil then
				error("Cannot read " .. args.path .. ": No such file or directory (os error 2)", 0)
			end
			if type(found) == "string" then
				return { text = found }
			end
			return found
		end
		fakes.files_read = function(args)
			local text = file(args).text or ""
			if args.offset then
				text = string.sub(text, math.min(args.offset, #text) + 1)
			end
			if args.limit then
				text = string.sub(text, 1, args.limit)
			end
			return text
		end
		fakes.files_list = function(args)
			local prefix = args.path == "." and "" or (string.gsub(args.path, "/$", "") .. "/")
			local names = {}
			local folders = {}
			for path, found in pairs(files) do
				if string.sub(path, 1, #prefix) == prefix then
					local rest = string.sub(path, #prefix + 1)
					local slash = string.find(rest, "/")
					if slash == nil then
						local text = type(found) == "string" and found or (found.text or "")
						local modified = type(found) == "table" and found.modified or 0
						table.insert(names, { name = rest, dir = false, size = #text, modified = modified })
					elseif not folders[string.sub(rest, 1, slash - 1)] then
						-- A folder is there when a file is under it.
						folders[string.sub(rest, 1, slash - 1)] = true
						table.insert(names, { name = string.sub(rest, 1, slash - 1), dir = true, size = 0, modified = 0 })
					end
				end
			end
			table.sort(names, function(a, b)
				return a.name < b.name
			end)
			return array(names)
		end
		-- A file's own `frontmatter`, else its text split at `---` lines
		-- with each `key: value` line a string: enough for a test's files.
		fakes.files_frontmatter = function(args)
			local found = file(args)
			if found.frontmatter then
				return found.frontmatter
			end
			local text = found.text or ""
			local name = string.match(args.path, "([^/]+)$") or args.path
			if string.sub(text, 1, 4) ~= "---\n" then
				return { error = name .. " does not start with frontmatter (---)" }
			end
			local close = string.find(text, "\n---\n", 4, true) or string.find(text, "\n---$", 4)
			if close == nil then
				return { error = name .. "'s frontmatter has no closing ---" }
			end
			local keys = array({})
			for line in string.gmatch(string.sub(text, 5, close), "([^\n]+)") do
				local key, value = string.match(line, "^([%w_%-]+):%s*(.-)%s*$")
				if key then
					table.insert(keys, { key = key, kind = value == "" and "null" or "string", text = value ~= "" and value or json.null })
				end
			end
			return { keys = keys, body = string.sub(text, close + 5) }
		end
		fakes.files_roots = function()
			return spec.roots or {}
		end
		fakes.files_image = function(args)
			local found = file(args)
			local image = found.image and table.clone(found.image) or {}
			image.size = found.size or #(found.text or "")
			return image
		end
		fakes.blobs_put = function(args)
			local found = file(args)
			return { id = args.path, digest = "digest:" .. args.path, size_bytes = found.size or #(found.text or "") }
		end
		-- A blob saved out: the file it kept (by its id, the path it was
		-- kept from) written at `path`, or at `name (2).ext` and on when
		-- that is taken, as the host does; where it went.
		fakes.blobs_save = function(args)
			local from = files[args.blob.id]
			if from == nil then
				error("Cannot read the blob for " .. args.path .. ": it is not kept", 0)
			end
			local stem, ext = string.match(args.path, "^(.-)(%.[^./]*)$")
			if stem == nil or stem == "" or string.sub(stem, -1) == "/" then
				stem, ext = args.path, ""
			end
			local target, n = args.path, 1
			while files[target] ~= nil do
				n += 1
				target = stem .. " (" .. n .. ")" .. ext
			end
			files[target] = from
			return target
		end
		-- What it writes goes in `spec.files` too, by path as the plugin
		-- names it, for the test to read back (`run.files`); only with a
		-- folder `{ name, write = true }` (ADR 0050, gap L). A folder made
		-- is in `run.folders`.
		local writes = false
		for _, folder in ipairs(plugin.uses.files) do
			if type(folder) == "table" and folder.write == true then
				writes = true
			end
		end
		local function writable(path)
			if not writes then
				error("This plugin does not write " .. path .. ": its folder is not one `uses.files` names { name, write = true }", 0)
			end
		end
		fakes.files_write = function(args)
			writable(args.path)
			files[args.path] = args.text
		end
		fakes.files_remove = function(args)
			writable(args.path)
			if files[args.path] == nil then
				error("Cannot remove " .. args.path .. ": No such file or directory (os error 2)", 0)
			end
			files[args.path] = nil
		end
		fakes.files_rename = function(args)
			writable(args.path)
			writable(args.to)
			if files[args.path] == nil then
				error("Cannot move " .. args.path .. ": No such file or directory (os error 2)", 0)
			end
			files[args.to], files[args.path] = files[args.path], nil
		end
		fakes.files_mkdir = function(args)
			writable(args.path)
			folders_made[args.path] = true
		end
		-- `spec.remotes`: a folder, as the plugin names it, to its remote's
		-- URL; normalised as the host does.
		fakes.files_remote = function(args)
			local url = (spec.remotes or {})[args.path]
			if url == nil then
				return json.null
			end
			return { url = url, normalized = test.normalize_remote(url) }
		end
		-- Decodes a Claude Code encoded project name against the virtual
		-- filesystem in `spec.files` (longest-first DFS).
		fakes.files_decode_path = function(args)
			local encoded = args.encoded
			if type(encoded) ~= "string" or encoded == "" then
				return json.null
			end
			local function encode_part(text)
				local out = {}
				for _, c in utf8.codes(text) do
					local ascii = c < 128 and string.match(string.char(c), "%w") ~= nil
					table.insert(out, ascii and string.char(c) or "-")
				end
				return table.concat(out)
			end
			local stack = { { dir = "/", rest = encoded } }
			while #stack > 0 do
				local frame = table.remove(stack)
				if frame.rest == "" then
					return frame.dir
				end
				if string.sub(frame.rest, 1, 1) == "-" then
					local rest = string.sub(frame.rest, 2)
					local entries = fakes.files_list({ path = frame.dir })
					local fits = {}
					for _, entry in ipairs(entries) do
						if entry.dir then
							local enc = encode_part(entry.name)
							if string.sub(rest, 1, #enc) == enc then
								local after = string.sub(rest, #enc + 1)
								if after == "" or string.sub(after, 1, 1) == "-" then
									table.insert(fits, { name = entry.name, len = #enc })
								end
							end
						end
					end
					table.sort(fits, function(a, b)
						if a.len ~= b.len then
							return a.len > b.len
						end
						return a.name < b.name
					end)
					for j = #fits, 1, -1 do
						local fit = fits[j]
						local next_dir = frame.dir == "/" and ("/" .. fit.name) or (frame.dir .. "/" .. fit.name)
						table.insert(stack, { dir = next_dir, rest = string.sub(rest, fit.len + 1) })
					end
				end
			end
			return json.null
		end
		-- `spec.repositories`: heiko's folder for each repository, by name.
		fakes.files_repository = function(args)
			return (spec.repositories or {})[args.name] or json.null
		end
		-- `spec.repos`: the repositories heiko lists, `{ id, project, name,
		-- folder, remote }` each, normalised as the host does (ADR 0050,
		-- gap L); one that names no project is in the run's.
		fakes.files_repositories = function()
			local out = array({})
			for _, repo in ipairs(spec.repos or {}) do
				local listed = table.clone(repo)
				listed.id = listed.id or listed.name
				listed.project = listed.project or project
				listed.normalized = listed.remote and test.normalize_remote(listed.remote) or json.null
				table.insert(out, listed)
			end
			return out
		end
	end
	-- `infer` (single-shot) and `infer{ tools }` (rounds): `spec.infer`
	-- gives a function of the request or a sequence of answers; each
	-- request is recorded in `run.infers`.
	local infers = {}
	if plugin.uses and plugin.uses.infer then
		local answers = spec.infer
		local next_answer = 1
		local function take_infer(request)
			table.insert(infers, request)
			if answers == nil then
				return nil
			end
			if type(answers) == "function" then
				return answers(request)
			end
			local answer = answers[next_answer]
			next_answer += 1
			return answer
		end
		fakes.infer = function(request)
			local answer = take_infer(request)
			if answer == nil then
				return { ok = false, error = "this test's run gives no `infer`" }
			end
			if type(answer) == "table" and type(answer.ok) == "boolean" then
				return answer
			end
			if type(answer) == "table" and answer.error ~= nil then
				return { ok = false, error = answer.error, reason = answer.reason }
			end
			return { ok = true, value = answer }
		end
		fakes.infer_turn = function(request)
			local answer = take_infer(request)
			if answer == nil then
				answer = { text = "" }
			end
			if answer.error then
				return { ok = false, error = answer.error, reason = answer.reason }
			end
			local calls = array({})
			for i, call in ipairs(answer.calls or {}) do
				table.insert(calls, { id = "call_" .. #infers .. "_" .. i, name = call.name, args = call.args or {} })
			end
			local text = answer.text or ""
			return { ok = true, value = { text = text, calls = calls, message = { text = text, calls = calls } } }
		end
	end
	-- Archive files written with `cmd.archive`: `spec.archive` may give
	-- `{ path = fn, write = fn }`, or an in-memory map kept in `run.archive`.
	local archive = {}
	if plugin.uses and plugin.uses.archive then
		local made = 0
		fakes.archive_path = function(args)
			if spec.archive and type(spec.archive.path) == "function" then
				return spec.archive.path(args)
			end
			made += 1
			return "/archive/" .. tostring(args.kind or "file") .. "-" .. made .. ".txt"
		end
		fakes.archive_write = function(args)
			if spec.archive and type(spec.archive.write) == "function" then
				return spec.archive.write(args)
			end
			archive[args.path] = args.text
		end
	end
	-- What a job reaches with uses.chats: each project's store, and
	-- waking chats. Only a job gets them: `job` says when one runs.
	local in_job = false
	local function job_only(fake)
		return function(args)
			if not in_job then
				error("only a job reaches every project and wakes chats", 0)
			end
			return fake(args)
		end
	end
	if plugin.uses and plugin.uses.chats then
		local function store(args)
			stores[args.project] = stores[args.project] or {}
			return stores[args.project]
		end
		fakes.project_stores = job_only(function()
			local names = {}
			for name in pairs(stores) do
				table.insert(names, name)
			end
			table.sort(names)
			return array(names)
		end)
		install_store_fakes("project_store", store, job_only)
		if plugin.uses.search then
			install_search_fakes("project_search", function(args)
				return search_prefix .. ":project:" .. tostring(args.project or "default")
			end, job_only)
		end
		fakes.chat_wake = job_only(function(args)
			table.insert(woken, { run = args.run, text = args.text })
			local answer = spec.wake
			if type(answer) == "function" then
				answer = answer(args.run, args.text)
			end
			return answer or "started"
		end)
	end
	-- Elm chat, allow, ask/answer, and interface commands (ADR 0067).
	local chats_asked = array({})
	local agents_asked = array({})
	local allows_asked = array({})
	local asks_asked = array({})
	local answers_given = array({})
	local interfaces_asked = array({})
	if plugin.uses and plugin.uses.chats then
		local next_chat = 0
		fakes.chat_start = function(args)
			-- In the hook's own project and its home, unless it names
			-- others; another project's first repository is not known
			-- here, so a chat there names its `repo`.
			local at = args.project or project
			local repo = args.repo
			if repo == nil and at == project then
				repo = run_repos[1] and run_repos[1].name
			end
			if repo == nil then
				error("this test's run does not know the project `" .. tostring(at) .. "`: name its `repo`", 0)
			end
			-- `issue` is the issue the chat was started on, when it named one.
			table.insert(
				chats_asked,
				{ kind = "start", project = at, repo = repo, text = args.text, issue = args.issue }
			)
			local handler = spec.chats and spec.chats.start
			if type(handler) == "function" then
				local res = handler({ project = at, repo = repo, text = args.text, issue = args.issue })
				if type(res) == "string" then
					return { run = res, project = at, repo = repo }
				end
				return res
			end
			next_chat += 1
			return { run = "chat_" .. next_chat, project = at, repo = repo }
		end
		fakes.chat_steer = function(args)
			table.insert(chats_asked, { kind = "steer", run = args.run, text = args.text })
			local handler = spec.chats and spec.chats.steer
			if type(handler) == "function" then
				local res = handler({ run = args.run, text = args.text })
				if res ~= nil then
					return res
				end
			end
			return { run = args.run }
		end
	end
	if plugin.uses and plugin.uses.agents then
		local function dispatch_agent(method, args, default)
			table.insert(agents_asked, { method = method, args = args })
			local handler = spec.agents and spec.agents[method]
			if type(handler) == "function" then
				return handler(args)
			elseif handler ~= nil then
				return handler
			end
			return default
		end
		fakes.agents_overview = function(args)
			return dispatch_agent("overview", args, { agents = array({}) })
		end
		fakes.agents_notify = function(args)
			return dispatch_agent("notify", args, { ok = true })
		end
		fakes.agents_asked = function(args)
			return dispatch_agent("asked", args, { id = json.null })
		end
		fakes.agents_ask = function(args)
			return dispatch_agent("ask", args, { id = "ask_1" })
		end
		fakes.agents_waiting = function(args)
			return dispatch_agent("waiting", args, array({}))
		end
		fakes.agents_hops_of = function(args)
			return dispatch_agent("hops_of", args, { hops = 1 })
		end
		fakes.agents_send = function(args)
			return dispatch_agent("send", args, { ok = true })
		end
		fakes.agents_schedule = function(args)
			return dispatch_agent("schedule", args, {
				replaced = false,
				name = args.plan and args.plan.name or "s1",
				label = "once",
				next_local = "2026-10-12 09:30",
			})
		end
		fakes.agents_scheduled = function(args)
			return dispatch_agent("scheduled", args, {
				now_local = "2026-10-12 08:00",
				max_scheduled = 100,
				items = array({}),
			})
		end
		fakes.agents_unschedule = function(args)
			return dispatch_agent("unschedule", args, { removed = false })
		end
		fakes.agents_act = function(args)
			return dispatch_agent("act", args, json.null)
		end
	end
	fakes.allow = function(args)
		table.insert(allows_asked, { title = args.title, text = args.text or "" })
		local handler = spec.allow
		if type(handler) == "function" then
			return handler(args)
		elseif type(handler) == "table" then
			return handler
		end
		return { allowed = true, reason = "" }
	end
	fakes.ask = function(args)
		table.insert(asks_asked, { questions = args.questions })
		local handler = spec.ask
		if type(handler) == "function" then
			return handler(args)
		elseif type(handler) == "table" then
			return handler
		end
		error("this test's run gives no `ask` answer", 0)
	end
	fakes.answer = function(args)
		local entry = {
			call = args.call,
			answers = args.answers ~= json.null and args.answers or nil,
			declined = args.declined == true,
		}
		table.insert(answers_given, entry)
		if type(spec.answer) == "function" then
			spec.answer(entry)
		end
		return json.null
	end
	fakes.interface = function(args)
		table.insert(interfaces_asked, { action = args.action, args = args.args or {} })
		return json.null
	end
	-- The conversation `ctx.transcript()` gives: `spec.transcript`,
	-- optionally sliced by 1-based `{ from, limit }`.
	if plugin.uses and plugin.uses.transcript then
		fakes.transcript = function(args)
			local all = spec.transcript or array({})
			if type(args) ~= "table" or (args.from == nil and args.limit == nil) then
				return all
			end
			local from = math.max(1, math.floor(args.from or 1))
			local limit = args.limit and math.max(0, math.floor(args.limit)) or nil
			local out = array({})
			for i = from, #all do
				if limit ~= nil and #out >= limit then
					break
				end
				table.insert(out, all[i])
			end
			return out
		end
	end
	local run = {
		store = kept,
		app_store = app_kept,
		stores = stores,
		-- The files, as the plugin wrote them, and the folders it made.
		files = files,
		folders = folders_made,
		archive = archive,
		-- Each round `infer{ tools }` asked.
		infers = infers,
		woken = woken,
		chats = chats_asked,
		agents = agents_asked,
		allows = allows_asked,
		asks = asks_asked,
		answers = answers_given,
		interfaces = interfaces_asked,
		job_state = spec.job_state or {},
		state = spec.state or {},
		-- Which secrets are set, by name: what `ctx.secrets` and `keep` left.
		secrets = secrets,
		notices = notices,
		logs = {},
		data = {
			-- `live` and `decide`, as an action sees them: `spec.live`, and
			-- whether there is `spec.decide`.
			run = {
				id = spec.id or "test",
				kind = spec.kind or "main",
				project = project,
				repos = run_repos,
				repo_kind = spec.repo_kind,
				model = "test",
				turn = 1,
				live = spec.live == true,
				decide = spec.decide ~= nil,
			},
			now = {
				unix = unix_of(now),
				iso = now,
				weekday = weekday(now),
				["local"] = local_of(unix_of(now), offset),
				offset = offset,
				ms = unix_of(now) * 1000,
			},
			-- The project the hook works in, with all its repositories.
			project = {
				id = project,
				name = spec.project_name or project,
				repos = project_repos,
			},
			settings = merge_settings(defaults, spec.settings),
			models = spec.models or array({}),
		},
	}
	-- The command `c` carried out on the fakes, as the host carries it
	-- out: `{ ok, values }`, or `{ ok = false, error }`.
	local function execute(c)
		local op, args = c.op, c.args or {}
		if op == "all" then
			local answers = array({})
			for _, each in ipairs(args) do
				table.insert(answers, execute(each))
			end
			return { ok = true, values = { answers } }
		end
		local f = fakes[op]
		if f == nil then
			return { ok = false, error = "this test's run gives no " .. op }
		end
		local results = table.pack(pcall(f, args))
		if not results[1] then
			return { ok = false, error = tostring(results[2]) }
		end
		local values = {}
		for i = 2, results.n do
			local value = results[i]
			if value == nil then
				value = json.null
			end
			values[i - 1] = value
		end
		return { ok = true, values = values }
	end
	-- One actor a model: the run's, and a job's.
	local actors = {}
	local function actor_of(slot)
		local found = actors[slot]
		-- A test may set the model whole: the actor takes it.
		if found == nil or rawget(run, slot) ~= found.model then
			found = heiko._actor(plugin, run[slot] or {})
			actors[slot] = found
			run[slot] = found.model
		end
		return found
	end
	local next_id = 0
	-- What a step did, done: its given commands carried out, its log kept.
	-- If any given command fails, roll the actor model back to `before` just
	-- as the host's mailbox does (ADR 0056, ADR 0067).
	local function after(actor, before, step, id)
		for _, given in ipairs(step.given) do
			local answer = execute(given)
			if not answer.ok then
				actor.restore(before, id)
				error(answer.error, 0)
			end
		end
		for _, line in ipairs(step.logs) do
			table.insert(run.logs, line)
		end
	end
	-- `hook(input, model, env)` as the host calls it (ADR 0056): a step,
	-- and while it awaits, the command carried out on the fakes and its
	-- answer taken in the next, to its end. `context.run` is `env.run`
	-- in place of the run's own, `context.slot` the model ("state", or
	-- "job_state" for a job), `context.job` gives a job's reaches, and
	-- `context.drafts` an action's drafts and `context.seen` the model its
	-- device had.
	local function call_in(context, hook, input)
		local slot = context.slot or "state"
		local actor = actor_of(slot)
		local env = {
			run = context.run or run.data.run,
			-- A hook with a project has it; `app`, a job and setup have none.
			project = if not context.app and (context.run or run.data.run).project ~= nil then run.data.project else nil,
			now = run.data.now,
			settings = run.data.settings,
			models = run.data.models,
			drafts = context.drafts,
			seen = context.seen,
		}
		next_id += 1
		local id = "h" .. next_id
		local was_job = in_job
		in_job = context.job == true
		local before = deep_copy(actor.model)
		local step = actor.deliver({ kind = "call", id = id, hook = hook, input = input, env = env })
		after(actor, before, step, id)
		while step.waits[id] ~= nil do
			local answer = execute(step.waits[id])
			answer.kind, answer.id = "answer", id
			before = deep_copy(actor.model)
			step = actor.deliver(answer)
			after(actor, before, step, id)
		end
		in_job = was_job
		local ended = step.ended[id]
		if ended.error ~= nil then
			error(ended.error, 0)
		end
		if ended.value == json.null then
			return nil
		end
		return ended.value
	end
	local function call(hook, input)
		return call_in({}, hook, input)
	end
	-- A drawing of the model: `view(model, env)`, or `hook(input, model,
	-- env)`, from a frozen copy.
	local function draw(hook, input)
		local env = {
			run = run.data.run,
			project = run.data.project,
			now = run.data.now,
			settings = run.data.settings,
			models = run.data.models,
		}
		return actor_of("state").draw_with(hook, input, env)
	end
	-- Whether a job's reaches are on: `t.hooks` keeps it for each hook it
	-- has under way.
	function run:_in_job(on)
		if on ~= nil then
			in_job = on
		end
		return in_job
	end
	local function need(hook, name)
		if hook == nil then
			error("the plugin has no " .. name, 3)
		end
		return hook
	end
	function run:before_tool(c)
		return call(need(plugin.before_tool, "before_tool"), c)
	end
	function run:before_stop(stop)
		return call(need(plugin.before_stop, "before_stop"), stop)
	end
	function run:turn_end(turn)
		return call(need(plugin.turn_end, "turn_end"), turn)
	end
	function run:run_end(e)
		return call(need(plugin.run_end, "run_end"), e)
	end
	function run:start(plan)
		return call(need(plugin.start, "start"), plan)
	end
	function run:before_request(request)
		return call(need(plugin.before_request, "before_request"), request)
	end
	function run:after_tool_result(result)
		return call(need(plugin.after_tool_result, "after_tool_result"), result)
	end
	function run:rewrite_context(view)
		return call(need(plugin.rewrite_context, "rewrite_context"), view)
	end
	function run:rewritten(info)
		return call(need(plugin.rewritten, "rewritten"), info)
	end
	function run:on_event(event)
		return call(need(plugin.on_event, "on_event"), event)
	end
	function run:title(task)
		return call(need(plugin.title, "title"), task)
	end
	function run:notify(notice)
		return call(need(plugin.notify, "notify"), notice)
	end
	function run:pr_draft(input)
		return call(need(plugin.pr_draft, "pr_draft"), input)
	end
	function run:agent_policy(op, input)
		local policy = need(plugin.agent_policy, "agent_policy")
		return call(need(policy[op], "agent_policy." .. tostring(op)), input)
	end
	-- `f(model, env)` as a hook outside any run: for a test of a module
	-- the plugin's hooks call, which may await.
	function run:call(f)
		return call_in({ run = {} }, function(_, model, env)
			return f(model, env)
		end, nil)
	end
	function run:job(name)
		local job = need((plugin.jobs or {})[name], "job " .. name)
		-- A job is outside any run, with a state of its own: `run.job_state`.
		return call_in({ run = {}, slot = "job_state", job = true }, job.run, nil)
	end
	function run:view()
		return draw(need(plugin.view, "view"), nil)
	end
	-- The settings page, of `settings` or the run's.
	function run:settings_view(settings)
		local page = need(plugin.settings and plugin.settings.view, "settings.view")
		return draw(page, settings ~= nil and merge_settings(defaults, settings) or run.data.settings)
	end
	-- `seen` is the model as the device that sent the action had it
	-- (`env.seen`): the run's own, as it stands, when not given; an
	-- older one for a device behind.
	function run:action(name, args, seen)
		args = args or {}
		local hook = need((plugin.actions or {})[name], "action " .. name)
		return call_in({ drafts = args.drafts, seen = seen or deep_copy(actor_of("state").model) }, hook, args)
	end
	-- `call` is the call's id, `ctx.run.call`: "call_1" when not given.
	-- What the tool `name` answers: for `heiko.reply(text, data)`, the
	-- text the model reads and the data its step reads.
	function run:tool(name, args, call_id)
		local tool = need((plugin.tools or {})[name], "tool " .. name)
		local of = table.clone(run.data.run)
		of.call = call_id or "call_1"
		local value = call_in({ run = of }, tool.call, args or {})
		if type(value) == "table" and type(value.heiko_reply) == "table" then
			return value.heiko_reply.text, value.heiko_reply.data
		end
		return value
	end
	-- Starts a tool hook up to its first awaited command (or end), returning a
	-- pending handle (`h.waits`, `h:answer(val)`, `h:fail(err)`, `h:cancel(why)`)
	-- for testing interleaved actor hooks and UI actions (ADR 0056, ADR 0067).
	function run:begin_tool(name, args, call_id)
		local tool = need((plugin.tools or {})[name], "tool " .. name)
		local of = table.clone(run.data.run)
		of.call = call_id or "call_1"
		local actor = actor_of("state")
		local env = {
			run = of,
			project = run.data.project,
			now = run.data.now,
			settings = run.data.settings,
			models = run.data.models,
		}
		next_id += 1
		local id = "h" .. next_id
		local handle = { id = id, done = false }
		local function unwrap_reply(value)
			if value == json.null then
				return nil
			end
			if type(value) == "table" and type(value.heiko_reply) == "table" then
				return value.heiko_reply.text, value.heiko_reply.data
			end
			return value
		end
		local function take_step(msg)
			local before = deep_copy(actor.model)
			local step = actor.deliver(msg)
			after(actor, before, step, id)
			handle.waits = step.waits[id]
			if step.ended[id] ~= nil then
				handle.done = true
				local ended = step.ended[id]
				if ended.error ~= nil then
					error(ended.error, 0)
				end
				return unwrap_reply(ended.value)
			end
			return nil
		end
		take_step({ kind = "call", id = id, hook = tool.call, input = args or {}, env = env })
		function handle:answer(value)
			local values = { if value == nil then json.null else value }
			return take_step({ kind = "answer", id = id, ok = true, values = values })
		end
		function handle:fail(err)
			return take_step({ kind = "answer", id = id, ok = false, error = tostring(err) })
		end
		function handle:cancel(why)
			return take_step({ kind = "cancel", id = id, why = tostring(why or "cancelled") })
		end
		return handle
	end
	-- Moves the run's clock to `iso`.
	function run:at(iso)
		local u = unix_of(iso)
		run.data.now = {
			unix = u,
			iso = iso,
			weekday = weekday(iso),
			["local"] = local_of(u, offset),
			offset = offset,
			ms = u * 1000,
		}
		return run
	end
	function run:page(name, params)
		local page = need((plugin.pages or {})[name], "page " .. name)
		local given = table.clone(params or {})
		given.project = given.project or project
		return call(page, given)
	end
	function run:project_data()
		return call(need(plugin.project_data, "project_data"), nil)
	end
	-- What it keeps of the app, the page it draws of it, and the commands
	-- it lists of it (ADR 0050, gap K).
	-- Of the app: no project, so no `env.project`.
	function run:app()
		return call_in({ app = true }, need(plugin.app, "app"), nil)
	end
	function run:app_page(app)
		return call_in({ app = true }, need(plugin.page, "page"), app)
	end
	-- One of its forge's hooks (`heiko.forge`), with `input`.
	function run:forge(name, input)
		local forge = need(plugin.forge, "forge")
		return call(need(forge[name], "forge." .. name), input or {})
	end
	-- Its step of first-run setup of what `app` keeps, with the
	-- repositories `picked` so far as `ctx.run.picked` (ADR 0050, gap L).
	function run:setup(app, picked)
		return call_in({ run = { kind = "app", picked = picked } }, need(plugin.setup, "setup"), app)
	end
	-- Its page `name` of the app, outside any repository (ADR 0050, gap
	-- L), with `params` and what its `drafts` hold, `params.drafts`.
	function run:app_page_of(name, params)
		local page = need((plugin.pages or {})[name], "page " .. name)
		return call_in({ run = { kind = "app" } }, page, table.clone(params or {}))
	end
	function run:models(app)
		return call_in({ app = true }, need(plugin.models, "models"), app)
	end
	function run:commands(app)
		local listed = need(plugin.listed, "listed commands")
		return call_in({ app = true }, function(input)
			return listed.list(input)
		end, app)
	end
	function run:recover(input)
		return call(need(plugin.recover, "recover"), input)
	end
	-- A run of the project started (ADR 0075): `input` is `{ run, issue?,
	-- parent?, text, repo? }`, `repo` the run's home when not given. What
	-- `run_started` answers: the id of the run's issue, or nil.
	function run:started(input)
		local given = table.clone(input or {})
		given.repo = given.repo or (run_repos[1] and run_repos[1].name)
		local id = call(need(plugin.run_started, "run_started"), given)
		if id == json.null then
			return nil
		end
		return id
	end
	-- A run of the project landed: `input` is `{ run, repos = { names } }`.
	function run:landed(input)
		return call(need(plugin.run_landed, "run_landed"), input)
	end
	-- The step the tool `name` gives a call with arguments `c` that
	-- answered `result` (ADR 0064): what `heiko.reply` gave its step, or
	-- the result itself.
	function run:step(name, c, result)
		local tool = need((plugin.tools or {})[name], "tool " .. name)
		local step = need(tool.step, "step for " .. name)
		if type(result) == "table" and type(result.heiko_reply) == "table" then
			result = result.heiko_reply.data
		end
		return draw(step, { call = c, result = result })
	end
	return run
end

-- The agent the tests are of, as the test script hands it over.
local function the_agent()
	return test._agent or error("no agent under test", 3)
end

-- A fake agent for tests (ADR 0037): `spec` may give `state`, by
-- trigger. Its methods run its triggers' Luau as the host would, with
-- no network.
function test.agent(spec)
	spec = spec or {}
	local agent = the_agent()
	local fake = { state = spec.state or {} }
	local function trigger(name)
		local found = (agent.triggers or {})[name]
		if found == nil then
			error("the agent has no trigger `" .. tostring(name) .. "`", 3)
		end
		return found
	end
	-- What it declares, as the host reads it.
	function fake:describe()
		return heiko._describe_agent(agent)
	end
	-- The event a stream's frame is, or nil, as the host reads it: its
	-- id as text. The stream's state carries on from frame to frame.
	function fake:parse(name, frame)
		local t = trigger(name)
		if type(t.parse) ~= "function" then
			error("trigger `" .. name .. "` has no `parse`", 2)
		end
		fake.state[name] = fake.state[name] or {}
		return heiko._parse_one(name, t, frame, fake.state[name])
	end
	-- The events a poll's result makes: one per item whose key it has
	-- not seen; the first poll only records keys.
	function fake:poll(name, result)
		trigger(name)
		local state = fake.state[name] or {}
		fake.state[name] = state
		local first = state.seen == nil
		local seen = {}
		for _, key in ipairs(state.seen or {}) do
			seen[tostring(key)] = true
		end
		state.seen = state.seen or {}
		local events = array({})
		for _, found in ipairs(heiko._poll_items(agent, name, result)) do
			if not seen[found.key] then
				seen[found.key] = true
				table.insert(state.seen, found.key)
				if not first then
					table.insert(events, { id = name .. ":" .. found.key, data = found.item })
				end
			end
		end
		-- The host keeps the last 10 000 keys.
		while #state.seen > heiko._POLL_KEYS do
			table.remove(state.seen, 1)
		end
		return events
	end
	return fake
end

require("heiko_test_hegel")(heiko, test, { same = same, shown = shown, deep_copy = deep_copy })

-- Runs every case, each on its own: what passed, why the rest failed,
-- and how long each took.
function heiko._run_tests()
	local results = array({})
	for _, case in ipairs(cases) do
		local began = os.clock()
		local ok, why = pcall(case.check)
		table.insert(results, {
			name = case.name,
			passed = ok,
			error = (not ok) and tostring(why) or json.null,
			millis = math.floor((os.clock() - began) * 1000 + 0.5),
		})
	end
	return results
end

-- Every loop's name and spec, for the host to run.
function heiko._loops()
	local out = array({})
	for _, loop in ipairs(loops) do
		table.insert(out, { name = loop.name, spec = loop.spec })
	end
	return out
end

-- The loop `name`'s check, on what its run came to.
function heiko._check_loop(name, run)
	for _, loop in ipairs(loops) do
		if loop.name == name then
			local ok, why = pcall(loop.check, run)
			return { passed = ok, error = (not ok) and tostring(why) or json.null }
		end
	end
	return { passed = false, error = "there is no loop " .. name }
end

-- Every screen test's name, for the host to run in a headless Rune runner.
function heiko._screens()
	local out = array({})
	for _, screen in ipairs(screens) do
		table.insert(out, { name = screen.name })
	end
	return out
end

local app_calls = setmetatable({}, { __mode = "k" })
require("heiko_client_test")(test, app_calls)

local function make_app()
	local function call(op, args)
		local req = { op = op }
		if args ~= nil then
			for k, v in pairs(args) do
				req[k] = v
			end
		end
		return tools.ui(req)
	end

	local app = {}
	app_calls[app] = call

	function app.screens()
		return call("screens")
	end

	function app:open(screen)
		return call("open", { screen = tostring(screen) })
	end

	function app:root()
		return call("root")
	end

	function app:render_tree(node)
		return call("render_tree", { node = node })
	end

	function app:take_tree_actions()
		return call("take_tree_actions")
	end

	function app:resize(width, height)
		return call("resize", { width = width, height = height })
	end

	function app:desktop()
		return self:resize(1440, 900)
	end

	function app:phone()
		return self:resize(390, 844)
	end

	-- The phone as the demo's `--phone` draws it, in the middle of a
	-- window 1440 × 900; the layout laws hold inside the phone.
	function app:preview()
		return call("preview")
	end

	function app:click(selector)
		return call("click", { selector = tostring(selector) })
	end

	function app:click_xy(x, y)
		return call("click_xy", { x = x, y = y })
	end

	function app:reset()
		return call("reset")
	end

	function app:fresh()
		return call("fresh")
	end

	function app:type(text)
		return call("type", { text = tostring(text) })
	end

	function app:key(keystrokes)
		return call("key", { keystrokes = tostring(keystrokes) })
	end

	function app:host_update(update)
		return call("host_update", { update = update })
	end

	function app:run_event(event)
		return call("run_event", { event = event })
	end

	function app:answer_pairing()
		return call("answer_pairing")
	end

	function app:seed_catalog(spec)
		return call("seed_catalog", { spec = spec })
	end

	function app:seed_run(spec)
		return call("seed_run", { spec = spec })
	end

	function app:composer_media(action, options)
		local args = table.clone(options or {})
		args.action = tostring(action)
		return call("composer_media", args)
	end

	function app:agent_form(action, options)
		local args = table.clone(options or {})
		args.action = tostring(action)
		return call("agent_form", args)
	end

	function app:issue_form(action, options)
		local args = table.clone(options or {})
		args.action = tostring(action)
		return call("issue_form", args)
	end

	function app:external_package(action, options)
		local args = table.clone(options or {})
		args.action = tostring(action)
		return call("external_package", args)
	end

	function app:elements()
		return call("elements")
	end

	function app:route()
		return call("route")
	end

	-- Observe the entire workspace queue, including local Pair and Ui events.
	-- Pairing secrets and binary CRDT deltas are omitted from the projection.
	function app:events()
		return call("events")
	end

	function app:take_events()
		return call("take_events")
	end

	function app:take_clipboard()
		return call("take_clipboard")
	end

	function app:take_open_urls()
		return call("take_open_urls")
	end

	-- This drains the same queue as take_open_urls but keeps action kinds.
	function app:take_desktop_actions()
		return call("take_desktop_actions")
	end

	function app:resolve_file_dialog(path)
		return call("resolve_file_dialog", { path = path })
	end

	function app:workspace_selection()
		return call("workspace_selection")
	end

	function app:assert_visible(selector)
		return call("assert_visible", { selector = tostring(selector) })
	end

	function app:assert_present(selector)
		return call("assert_present", { selector = tostring(selector) })
	end

	function app:assert_hittable(selector)
		return call("assert_hittable", { selector = tostring(selector) })
	end

	function app:assert_inside(selector, container)
		return call("assert_inside", { selector = tostring(selector), container = tostring(container) })
	end

	function app:assert_text(needle)
		return call("assert_text", { text = tostring(needle) })
	end

	function app:assert_route(expected)
		local got = self:route()
		if got ~= expected then
			error("expected route " .. tostring(expected) .. ", got " .. tostring(got), 2)
		end
	end

	function app:assert_layout_clean()
		return call("assert_layout_clean")
	end

	return app
end

-- Runs the screen test `name` with the host's Rune `app` driver.
function heiko._run_screen(name)
	for _, screen in ipairs(screens) do
		if screen.name == name then
			local ok, why = pcall(screen.check, make_app())
			return { passed = ok, error = (not ok) and tostring(why) or json.null }
		end
	end
	return { passed = false, error = "there is no screen test " .. name }
end

-- A Hegel property test backed by a live headless Rune `app` session.
-- One Rune session is reused across cases and reset before each case.
function test.screen_property(name, check, opts)
	local app = make_app()
	test.property(name, function(draw)
		app:reset()
		check(draw, app)
	end, opts)
	heiko._mark_last_property_screen()
end

-- Use the same weighted rules, assumptions, shrinking and replay as
-- test.machine. Reset the live driver even when replaying a shrunk case.
function test.screen_machine(name, spec, opts)
	local app = make_app()
	test.machine(name, {
		init = function(draw)
			app:reset()
			return spec.init(draw, app)
		end,
		rules = spec.rules,
		steps = spec.steps,
		invariant = spec.invariant,
	}, opts)
	heiko._mark_last_property_screen()
end

-- Makes every fixture, each on its own: its value, or why it failed.
function heiko._run_fixtures()
	local made = array({})
	for _, fixture in ipairs(fixtures) do
		local ok, value = pcall(fixture.make)
		table.insert(made, {
			name = fixture.name,
			value = ok and value or json.null,
			error = (not ok) and tostring(value) or json.null,
		})
	end
	return made
end

return test
