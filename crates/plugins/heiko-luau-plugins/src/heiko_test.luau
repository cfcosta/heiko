-- The test harness every Luau plugin's and agent's tests run with
-- (ADR 0027, ADR 0049): cases, fake runs, generators, properties and
-- machines, as `heiko.test`.

local heiko = require("heiko")

local test = {}
heiko.test = test
local cases, fixtures, loops, screens = array({}), array({}), array({}), array({})

function test.case(name, check)
	table.insert(cases, { name = tostring(name), check = check })
end

function test.fixture(name, make)
	table.insert(fixtures, { name = tostring(name), make = make })
end

function test.loop(name, spec, check)
	table.insert(loops, { name = tostring(name), spec = spec, check = check })
end

function test.screen(name, check)
	table.insert(screens, { name = tostring(name), check = check })
end

function test.png(width, height)
	return { png = { width = width, height = height } }
end

function test.bytes(base64)
	return { base64 = base64 }
end

local same = heiko.values.same
local deep_copy = heiko.values.copy
test.normalize_remote = heiko.files.normalize_remote

local function shown(value)
	return if type(value) == "table" then json.encode(value) else tostring(value)
end

local function fail_assert(what, detail)
	error((what and (what .. ": ") or "") .. detail, 3)
end

function test.equal(got, want, what)
	if not heiko.values.same_entries(got, want) then
		fail_assert(what, "expected " .. shown(want) .. ", got " .. shown(got))
	end
end

function test.contains(haystack, needle, what)
	needle = tostring(needle)
	if type(haystack) ~= "string" or string.find(haystack, needle, 1, true) == nil then
		fail_assert(what, "expected " .. shown(haystack) .. " to contain " .. shown(needle))
	end
end

function test.starts_with(text, prefix, what)
	prefix = tostring(prefix)
	if type(text) ~= "string" or not heiko.text.starts_with(text, prefix) then
		fail_assert(what, "expected " .. shown(text) .. " to start with " .. shown(prefix))
	end
end

function test.ends_with(text, suffix, what)
	suffix = tostring(suffix)
	if type(text) ~= "string" or not heiko.text.ends_with(text, suffix) then
		fail_assert(what, "expected " .. shown(text) .. " to end with " .. shown(suffix))
	end
end

function test.errors(fn, pattern, what)
	local ok, err = pcall(fn)
	if ok then
		fail_assert(what, "expected an error, but succeeded")
	end
	local msg = tostring(err)
	if pattern ~= nil and string.find(msg, tostring(pattern), 1, true) == nil then
		fail_assert(what, "expected error containing " .. shown(tostring(pattern)) .. ", got " .. shown(msg))
	end
	return msg
end

-- View-tree inspection helpers for testing `view()`, `pages`, and `step`.
local test_ui = {}
test.ui = test_ui

local UI_CHILD_LISTS = { "children", "items", "meta", "actions", "lead", "trailing" }
local UI_TEXT_KEYS = {
	"text", "label", "title", "subtitle", "detail", "placeholder",
	"name", "checks", "example", "command", "pill", "links", "age", "tool", "subject", "receipt",
}

local function walk_list(list, visit)
	if type(list) == "table" then
		for _, item in ipairs(list) do
			test_ui.walk(item, visit)
		end
	end
end

function test_ui.walk(node, visit)
	if type(node) ~= "table" then
		return
	end
	if type(node.piece) == "string" then
		visit(node)
	end
	for _, key in ipairs(UI_CHILD_LISTS) do
		walk_list(node[key], visit)
	end
	if type(node.tabs) == "table" then
		for _, tab in ipairs(node.tabs) do
			if type(tab) == "table" then
				walk_list(tab.children, visit)
			end
		end
	end
	if type(node.columns) == "table" then
		for _, col in ipairs(node.columns) do
			if type(col) == "table" and type(col.cards) == "table" then
				for _, card in ipairs(col.cards) do
					if type(card) == "table" then
						walk_list(card.children, visit)
					end
				end
			end
		end
	end
	if node.piece == "table" and type(node.rows) == "table" then
		for _, row in ipairs(node.rows) do
			walk_list(row, visit)
		end
	end
end

function test_ui.find(tree, kind, match)
	local out = array({})
	test_ui.walk(tree, function(node)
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

function test_ui.texts(tree)
	local out = array({})
	local function add(v)
		if type(v) == "string" and v ~= "" then
			table.insert(out, v)
		end
	end
	test_ui.walk(tree, function(node)
		for _, key in ipairs(UI_TEXT_KEYS) do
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

function test_ui.has_text(tree, needle)
	needle = tostring(needle)
	for _, s in ipairs(test_ui.texts(tree)) do
		if string.find(s, needle, 1, true) ~= nil then
			return true
		end
	end
	return false
end

function test.load()
	return test._plugin or error("no plugin under test", 2)
end

local DAYS = { "Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday" }
local SAKAMOTO = { 0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4 }

local function weekday(iso)
	local y, m, d = string.match(iso, "^(%d+)-(%d+)-(%d+)")
	y, m, d = tonumber(y), tonumber(m), tonumber(d)
	if not y then
		error("not an ISO date: " .. tostring(iso), 3)
	end
	if m < 3 then
		y -= 1
	end
	return DAYS[(y + y // 4 - y // 100 + y // 400 + SAKAMOTO[m] + d) % 7 + 1]
end

local function now_of(iso, offset)
	local u = rfc3339.parse(iso)
	return {
		unix = u,
		iso = iso,
		weekday = weekday(iso),
		["local"] = rfc3339.format_local(u, offset),
		offset = offset,
		ms = u * 1000,
	}
end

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

local function call_spec(handler, args, default)
	if type(handler) == "function" then
		return handler(args)
	elseif handler ~= nil then
		return handler
	end
	return if type(default) == "function" then default(args) else default
end

local function make_set(list)
	local out = {}
	for _, item in ipairs(list or {}) do
		out[item] = true
	end
	return out
end

-- In-memory store engine shared by `store_*`, `app_store_*`, and `project_store_*`.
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

local function sorted_prefix_keys(target, prefix, from_k, to_k, reverse)
	local keys = {}
	for key in pairs(target) do
		if string.sub(key, 1, #prefix) == prefix and (from_k == nil or key >= from_k) and (to_k == nil or key < to_k) then
			table.insert(keys, key)
		end
	end
	if reverse then
		table.sort(keys, function(a, b)
			return a > b
		end)
	else
		table.sort(keys)
	end
	return keys
end

local function scan_prefix(target, prefix, limit, pred)
	local out = array({})
	for _, key in ipairs(sorted_prefix_keys(target, prefix, nil, nil, true)) do
		if pred(target[key]) then
			table.insert(out, { key = key, value = deep_copy(target[key]) })
			if #out >= limit then
				break
			end
		end
	end
	return out
end

local function list_on(target, args)
	local limit = args.limit or 10000
	if limit <= 0 then
		return array({})
	end
	local keys = sorted_prefix_keys(target, args.prefix or "", args.from, args.to, args.reverse == true)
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
	local limit = math.clamp(math.floor(tonumber(args.limit) or 20), 0, 500)
	if args.regex == true then
		local pat = "(?im)(?:" .. query .. ")"
		local ok_pat, err_pat = pcall(regex.is_match, pat, "")
		if not ok_pat then
			error(tostring(err_pat), 0)
		end
		if limit == 0 or heiko.text.trim(query) == "" then
			return array({})
		end
		return scan_prefix(target, prefix, limit, function(val)
			return regex.is_match(pat, searchable_text(val))
		end)
	end
	if limit == 0 or heiko.text.trim(query) == "" then
		return array({})
	end
	local q_tokens, seen_q = {}, {}
	for _, t in ipairs(search_tokens(query)) do
		if not seen_q[t] then
			seen_q[t] = true
			table.insert(q_tokens, t)
		end
	end
	if #q_tokens == 0 then
		local needle = unicode.lowercase(heiko.text.trim(query))
		return scan_prefix(target, prefix, limit, function(val)
			return string.find(unicode.lowercase(searchable_text(val)), needle, 1, true) ~= nil
		end)
	end
	-- BM25 scoring over matching keys.
	local docs, df, total_len = {}, {}, 0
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
		return if a.score ~= b.score then a.score > b.score else a.key > b.key
	end)
	local out = array({})
	for i = 1, math.min(#scored, limit) do
		local item = scored[i]
		table.insert(out, { key = item.key, value = deep_copy(item.value), score = item.score })
	end
	return out
end

local STORE_OPS = {
	get = function(target, args)
		local value = target[args.key]
		return if value == nil then json.null else deep_copy(value)
	end,
	get_many = get_many_on,
	put = function(target, args)
		target[args.key] = deep_copy(args.value)
	end,
	delete = function(target, args)
		target[args.key] = nil
	end,
	commit = commit_on,
	list = list_on,
	search = search_on,
}

local function install_store_fakes(fakes, prefix_op, get_target, wrap)
	for op, fn in pairs(STORE_OPS) do
		local handler = function(args)
			return fn(get_target(args), args)
		end
		fakes[prefix_op .. "_" .. op] = if wrap then wrap(handler) else handler
	end
end

local function install_search_fakes(fakes, prefix_op, get_scope, wrap)
	for _, op in ipairs({ "upsert", "delete", "clear", "reindex", "query" }) do
		local handler = function(args)
			if tools == nil or tools.search == nil then
				error("search test host is not available", 0)
			end
			return tools.search({ scope = get_scope(args), op = op, args = args or {} })
		end
		fakes[prefix_op .. "_" .. op] = if wrap then wrap(handler) else handler
	end
end

local function redact_literal(text, needle, replacement)
	local out, from = {}, 1
	while true do
		local s, e = string.find(text, needle, from, true)
		if s == nil then
			table.insert(out, string.sub(text, from))
			return table.concat(out)
		end
		table.insert(out, string.sub(text, from, s - 1))
		table.insert(out, replacement)
		from = e + 1
	end
end

local function install_http_fakes(fakes, secrets, allowed_secrets, spec, plugin)
	local allowed_hosts = make_set(plugin.uses.network)
	local function check_secret(name)
		if not allowed_secrets[name] then
			error("this plugin does not use the secret `" .. tostring(name) .. "`: add it to `uses.secrets`", 0)
		end
	end
	local function check_secret_markers(value)
		if type(value) ~= "table" then
			return
		end
		if type(value["$secret"]) == "string" then
			check_secret(value["$secret"])
			return
		end
		for k, v in pairs(value) do
			if k ~= "keep" then
				check_secret_markers(v)
			end
		end
	end
	fakes.http = function(request)
		if spec.http == nil then
			error("this test's run gives no `http`", 0)
		end
		if type(request) == "table" and type(request.url) == "string" then
			local host = string.match(request.url, "^https?://([^/:?#]+)")
			if host == nil or not allowed_hosts[host] then
				error("this plugin does not reach `" .. tostring(host or "") .. "`: add it to `uses.network`", 0)
			end
		end
		check_secret_markers(request)
		if type(request) == "table" and type(request.keep) == "table" and type(request.keep.secret) == "string" then
			check_secret(request.keep.secret)
		end
		local got = spec.http(request)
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
				if type(got.body) == "string" then
					got.body = redact_literal(got.body, value, hidden)
				end
				if type(got.headers) == "table" then
					got.headers = table.clone(got.headers)
					for hk, hv in pairs(got.headers) do
						if type(hv) == "string" then
							got.headers[hk] = redact_literal(hv, value, hidden)
						end
					end
				end
			end
		end
		return got
	end
	if next(allowed_secrets) ~= nil then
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

local function dir_prefix(path)
	return if path == "." then "" else (string.gsub(path, "/$", "") .. "/")
end

local function install_files_fakes(fakes, files, folders_made, spec, plugin, project)
	local function file(args)
		local found = files[args.path]
		if found == nil then
			error("Cannot read " .. args.path .. ": No such file or directory (os error 2)", 0)
		end
		return if type(found) == "string" then { text = found } else found
	end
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
	fakes.files_read = function(args)
		local text = file(args).text or ""
		if args.offset then
			text = string.sub(text, math.min(args.offset, #text) + 1)
		end
		return if args.limit then string.sub(text, 1, args.limit) else text
	end
	fakes.files_list = function(args)
		local prefix, names, folders = dir_prefix(args.path), {}, {}
		for path, found in pairs(files) do
			if string.sub(path, 1, #prefix) == prefix then
				local rest = string.sub(path, #prefix + 1)
				local slash = string.find(rest, "/")
				if slash == nil then
					local text = if type(found) == "string" then found else (found.text or "")
					table.insert(names, { name = rest, dir = false, size = #text, modified = if type(found) == "table" then (found.modified or 0) else 0 })
				else
					local sub = string.sub(rest, 1, slash - 1)
					if not folders[sub] then
						folders[sub] = true
						table.insert(names, { name = sub, dir = true, size = 0, modified = 0 })
					end
				end
			end
		end
		table.sort(names, function(a, b)
			return a.name < b.name
		end)
		return array(names)
	end
	fakes.files_count = function(args)
		local prefix = dir_prefix(args.path)
		local max_files, max_depth, count = tonumber(args.max_files) or 1000, tonumber(args.max_depth) or 16, 0
		for path in pairs(files) do
			if string.sub(path, 1, #prefix) == prefix then
				local _, depth = string.gsub(string.sub(path, #prefix + 1), "/", "")
				if depth <= max_depth then
					count += 1
					if count >= max_files then
						return count
					end
				end
			end
		end
		return count
	end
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
				table.insert(keys, { key = key, kind = if value == "" then "null" else "string", text = if value ~= "" then value else json.null })
			end
		end
		return { keys = keys, body = string.sub(text, close + 5) }
	end
	fakes.files_roots = function()
		return spec.roots or {}
	end
	fakes.files_image = function(args)
		local found = file(args)
		local image = if found.image then table.clone(found.image) else {}
		image.size = found.size or #(found.text or "")
		return image
	end
	fakes.blobs_put = function(args)
		local found = file(args)
		return { id = args.path, digest = "digest:" .. args.path, size_bytes = found.size or #(found.text or "") }
	end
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
	fakes.files_remote = function(args)
		local url = (spec.remotes or {})[args.path]
		return if url == nil then json.null else { url = url, normalized = test.normalize_remote(url) }
	end
	fakes.files_repository = function(args)
		return (spec.repositories or {})[args.name] or json.null
	end
	fakes.files_repositories = function()
		local out = array({})
		for _, repo in ipairs(spec.repos or {}) do
			local listed = table.clone(repo)
			listed.id = listed.id or listed.name
			listed.project = listed.project or project
			listed.normalized = if listed.remote then test.normalize_remote(listed.remote) else json.null
			table.insert(out, listed)
		end
		return out
	end
end

local AGENT_DEFAULTS = {
	overview = function() return { agents = array({}) } end,
	notify = function() return { ok = true } end,
	asked = function() return { id = json.null } end,
	ask = function() return { id = "ask_1" } end,
	waiting = function() return array({}) end,
	hops_of = function() return { hops = 1 } end,
	send = function() return { ok = true } end,
	schedule = function(args)
		return { replaced = false, name = args.plan and args.plan.name or "s1", label = "once", next_local = "2026-10-12 09:30" }
	end,
	scheduled = function() return { now_local = "2026-10-12 08:00", max_scheduled = 100, items = array({}) } end,
	unschedule = function() return { removed = false } end,
	act = function() return json.null end,
}

local RUN_HOOKS = {
	"before_tool", "before_stop", "turn_end", "run_end", "start",
	"before_request", "after_tool_result", "rewrite_context", "rewritten",
	"on_event", "title", "notify", "pr_draft", "project_data", "recover",
}

local APP_HOOKS = { app = "app", app_page = "page", models = "models" }

local function unwrap_reply(value)
	if value == json.null then
		return nil
	end
	if type(value) == "table" and type(value.heiko_reply) == "table" then
		return value.heiko_reply.text, value.heiko_reply.data
	end
	return value
end

function test.run(spec)
	spec = spec or {}
	local plugin = test.load()
	local uses = plugin.uses or {}
	local defaults = plugin.settings and plugin.settings.default or {}
	local now = spec.now or "2026-01-05T09:00:00Z"
	local offset = spec.offset or 0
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
	local project_repos = if spec.project_repos then repos_of(spec.project_repos) else run_repos

	local kept, app_kept, stores = spec.store or {}, spec.app_store or {}, spec.stores or {}
	stores[project] = kept
	local files, folders_made = spec.files or {}, {}
	local secrets, notices, infers, woken = spec.secrets or {}, array({}), {}, {}
	local chats_asked, agents_asked = array({}), array({})
	local allows_asked, asks_asked, answers_given, interfaces_asked = array({}), array({}), array({}), array({})
	local allowed_tools = make_set(uses.tools)
	local allowed_secrets = make_set(uses.secrets)

	local fakes = {
		time_local = function(args) return rfc3339.format_local(args.at, offset) end,
		time_parse = function(args) return rfc3339.parse_local(args.text, offset) or json.null end,
		time_duration = function(args) return heiko.time.parse_duration(args.text) or json.null end,
		tool_call = function(call)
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
			return call_spec(fake, call.args)
		end,
		allow = function(args)
			table.insert(allows_asked, { title = args.title, text = args.text or "" })
			return call_spec(spec.allow, args, { allowed = true, reason = "" })
		end,
		ask = function(args)
			table.insert(asks_asked, { questions = args.questions })
			if spec.ask == nil then
				error("this test's run gives no `ask` answer", 0)
			end
			return call_spec(spec.ask, args)
		end,
		answer = function(args)
			local entry = {
				call = args.call,
				answers = if args.answers ~= json.null then args.answers else nil,
				declined = args.declined == true,
			}
			table.insert(answers_given, entry)
			if type(spec.answer) == "function" then
				spec.answer(entry)
			end
			return json.null
		end,
		interface = function(args)
			table.insert(interfaces_asked, { action = args.action, args = args.args or {} })
			return json.null
		end,
	}

	if spec.measure ~= nil then
		fakes.measure = function(rewrite) return call_spec(spec.measure, rewrite) end
	end
	if uses.decide then
		fakes.decide = function(args)
			local f = spec.decide and spec.decide[args.fn]
			if f == nil then
				error("The decider is not available in this run", 0)
			end
			return f(args.request)
		end
	end
	if uses.store then
		install_store_fakes(fakes, "store", function() return kept end)
		install_store_fakes(fakes, "app_store", function() return app_kept end)
	end
	local search_prefix = spec.search_scope
	if type(search_prefix) ~= "string" or search_prefix == "" then
		test._next_search_run = (test._next_search_run or 0) + 1
		search_prefix = "run-" .. tostring(test._next_search_run)
	end
	if uses.search then
		install_search_fakes(fakes, "search", function() return search_prefix .. ":project:" .. tostring(spec.project or "default") end)
		install_search_fakes(fakes, "app_search", function() return search_prefix .. ":app" end)
	end
	if uses.network and #uses.network > 0 then
		install_http_fakes(fakes, secrets, allowed_secrets, spec, plugin)
	end
	if plugin.notify then
		fakes.desktop_notice = function(args)
			table.insert(notices, { title = args.title, body = args.body or "" })
			return json.null
		end
	end
	if uses.files then
		install_files_fakes(fakes, files, folders_made, spec, plugin, project)
	end
	if uses.infer then
		local answers, next_answer = spec.infer, 1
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
			local answer = take_infer(request) or { text = "" }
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

	local in_job = false
	local function job_only(fake)
		return function(args)
			if not in_job then
				error("only a job reaches every project and wakes chats", 0)
			end
			return fake(args)
		end
	end
	if uses.chats then
		local function store_of(args)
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
		install_store_fakes(fakes, "project_store", store_of, job_only)
		if uses.search then
			install_search_fakes(fakes, "project_search", function(args)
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
		local next_chat = 0
		fakes.chat_start = function(args)
			local at, repo = args.project or project, args.repo
			if repo == nil and at == project then
				repo = run_repos[1] and run_repos[1].name
			end
			if repo == nil then
				error("this test's run does not know the project `" .. tostring(at) .. "`: name its `repo`", 0)
			end
			local req = { project = at, repo = repo, text = args.text, issue = args.issue }
			table.insert(chats_asked, { kind = "start", project = at, repo = repo, text = args.text, issue = args.issue })
			local handler = spec.chats and spec.chats.start
			if type(handler) == "function" then
				local res = handler(req)
				return if type(res) == "string" then { run = res, project = at, repo = repo } else res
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
	if uses.agents then
		for method, default_fn in pairs(AGENT_DEFAULTS) do
			fakes["agents_" .. method] = function(args)
				table.insert(agents_asked, { method = method, args = args })
				return call_spec(spec.agents and spec.agents[method], args, default_fn)
			end
		end
	end
	if uses.transcript then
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
		store = kept, app_store = app_kept, stores = stores,
		files = files, folders = folders_made, infers = infers, woken = woken,
		chats = chats_asked, agents = agents_asked, allows = allows_asked,
		asks = asks_asked, answers = answers_given, interfaces = interfaces_asked,
		job_state = spec.job_state or {}, state = spec.state or {},
		secrets = secrets, notices = notices, logs = {},
		data = {
			run = {
				id = spec.id or "test", kind = spec.kind or "main", project = project,
				repos = run_repos, repo_kind = spec.repo_kind, model = spec.model or "test",
				external = if spec.external == true then true else nil, turn = 1,
				live = spec.live == true, decide = spec.decide ~= nil,
			},
			now = now_of(now, offset),
			project = { id = project, name = spec.project_name or project, repos = project_repos },
			settings = merge_settings(defaults, spec.settings),
			models = spec.models or array({}),
		},
	}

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
			values[i - 1] = if results[i] == nil then json.null else results[i]
		end
		return { ok = true, values = values }
	end

	local actors, next_id = {}, 0
	local function actor_of(slot)
		local found = actors[slot]
		if found == nil or rawget(run, slot) ~= found.model then
			found = heiko._actor(plugin, run[slot] or {})
			actors[slot] = found
			run[slot] = found.model
		end
		return found
	end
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
	local function call_in(context, hook, input)
		local actor = actor_of(context.slot or "state")
		local env_run = context.run or run.data.run
		local env = {
			run = env_run,
			project = if not context.app and env_run.project ~= nil then run.data.project else nil,
			now = run.data.now, settings = run.data.settings, models = run.data.models,
			drafts = context.drafts, seen = context.seen,
		}
		next_id += 1
		local id, was_job = "h" .. next_id, in_job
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
		return if ended.value == json.null then nil else ended.value
	end
	local function call(hook, input)
		return call_in({}, hook, input)
	end
	local function draw(hook, input)
		return actor_of("state").draw_with(hook, input, {
			run = run.data.run, project = run.data.project, now = run.data.now,
			settings = run.data.settings, models = run.data.models,
		})
	end
	local function need(hook, name)
		if hook == nil then
			error("the plugin has no " .. name, 3)
		end
		return hook
	end

	function run:_in_job(on)
		if on ~= nil then
			in_job = on
		end
		return in_job
	end
	for _, name in ipairs(RUN_HOOKS) do
		run[name] = function(_, input)
			return call(need(plugin[name], name), input)
		end
	end
	for method, field in pairs(APP_HOOKS) do
		run[method] = function(_, input)
			return call_in({ app = true }, need(plugin[field], field), input)
		end
	end
	function run:agent_policy(op, input)
		local policy = need(plugin.agent_policy, "agent_policy")
		return call(need(policy[op], "agent_policy." .. tostring(op)), input)
	end
	function run:call(f)
		return call_in({ run = {} }, function(_, model, env) return f(model, env) end, nil)
	end
	function run:job(name)
		return call_in({ run = {}, slot = "job_state", job = true }, need((plugin.jobs or {})[name], "job " .. name).run, nil)
	end
	function run:view()
		return draw(need(plugin.view, "view"), nil)
	end
	function run:settings_view(settings)
		local page = need(plugin.settings and plugin.settings.view, "settings.view")
		return draw(page, if settings ~= nil then merge_settings(defaults, settings) else run.data.settings)
	end
	function run:action(name, args, seen)
		args = args or {}
		local hook = need((plugin.actions or {})[name], "action " .. name)
		return call_in({ drafts = args.drafts, seen = seen or deep_copy(actor_of("state").model) }, hook, args)
	end
	function run:tool(name, args, call_id)
		local tool = need((plugin.tools or {})[name], "tool " .. name)
		local of = table.clone(run.data.run)
		of.call = call_id or "call_1"
		return unwrap_reply(call_in({ run = of }, tool.call, args or {}))
	end
	function run:begin_tool(name, args, call_id)
		local tool = need((plugin.tools or {})[name], "tool " .. name)
		local of = table.clone(run.data.run)
		of.call = call_id or "call_1"
		local actor = actor_of("state")
		local env = {
			run = of, project = run.data.project, now = run.data.now,
			settings = run.data.settings, models = run.data.models,
		}
		next_id += 1
		local id = "h" .. next_id
		local handle = { id = id, done = false }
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
			return take_step({ kind = "answer", id = id, ok = true, values = { if value == nil then json.null else value } })
		end
		function handle:fail(err)
			return take_step({ kind = "answer", id = id, ok = false, error = tostring(err) })
		end
		function handle:cancel(why)
			return take_step({ kind = "cancel", id = id, why = tostring(why or "cancelled") })
		end
		return handle
	end
	function run:at(iso)
		run.data.now = now_of(iso, offset)
		return run
	end
	function run:page(name, params)
		local page = need((plugin.pages or {})[name], "page " .. name)
		local given = table.clone(params or {})
		given.project = given.project or project
		return call(page, given)
	end
	function run:forge(name, input)
		local forge = need(plugin.forge, "forge")
		return call(need(forge[name], "forge." .. name), input or {})
	end
	function run:setup(app, picked)
		return call_in({ run = { kind = "app", picked = picked } }, need(plugin.setup, "setup"), app)
	end
	function run:app_page_of(name, params)
		return call_in({ run = { kind = "app" } }, need((plugin.pages or {})[name], "page " .. name), table.clone(params or {}))
	end
	function run:commands(app)
		local listed = need(plugin.listed, "listed commands")
		return call_in({ app = true }, function(input) return listed.list(input) end, app)
	end
	function run:started(input)
		local given = table.clone(input or {})
		given.repo = given.repo or (run_repos[1] and run_repos[1].name)
		local id = call(need(plugin.run_started, "run_started"), given)
		return if id == json.null then nil else id
	end
	function run:landed(input)
		return call(need(plugin.run_landed, "run_landed"), input)
	end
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

-- Fake agent for trigger tests (ADR 0037).
function test.agent(spec)
	spec = spec or {}
	local agent = test._agent or error("no agent under test", 3)
	local fake = { state = spec.state or {} }
	local function trigger(name)
		local found = (agent.triggers or {})[name]
		if found == nil then
			error("the agent has no trigger `" .. tostring(name) .. "`", 3)
		end
		return found
	end
	function fake:describe()
		return heiko._describe_agent(agent)
	end
	function fake:parse(name, frame)
		local t = trigger(name)
		if type(t.parse) ~= "function" then
			error("trigger `" .. name .. "` has no `parse`", 2)
		end
		fake.state[name] = fake.state[name] or {}
		return heiko._parse_one(name, t, frame, fake.state[name])
	end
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
		while #state.seen > heiko._POLL_KEYS do
			table.remove(state.seen, 1)
		end
		return events
	end
	return fake
end

require("heiko_test_hegel")(heiko, test, { same = same, shown = shown, deep_copy = deep_copy })

function heiko._run_tests()
	local results = array({})
	for _, case in ipairs(cases) do
		local began = os.clock()
		local ok, why = pcall(case.check)
		table.insert(results, {
			name = case.name, passed = ok,
			error = if ok then json.null else tostring(why),
			millis = math.floor((os.clock() - began) * 1000 + 0.5),
		})
	end
	return results
end

function heiko._loops()
	local out = array({})
	for _, loop in ipairs(loops) do
		table.insert(out, { name = loop.name, spec = loop.spec })
	end
	return out
end

function heiko._check_loop(name, run)
	for _, loop in ipairs(loops) do
		if loop.name == name then
			local ok, why = pcall(loop.check, run)
			return { passed = ok, error = if ok then json.null else tostring(why) }
		end
	end
	return { passed = false, error = "there is no loop " .. name }
end

function heiko._screens()
	local out = array({})
	for _, screen in ipairs(screens) do
		table.insert(out, { name = screen.name })
	end
	return out
end

local app_calls = setmetatable({}, { __mode = "k" })
require("heiko_client_test")(test, app_calls)

local APP_NO_ARG = {
	"root", "take_tree_actions", "preview", "reset", "fresh", "answer_pairing",
	"elements", "route", "events", "take_events", "take_clipboard",
	"take_open_urls", "take_desktop_actions", "workspace_selection", "assert_layout_clean",
}
local APP_ONE_ARG = {
	open = { "screen", true }, render_tree = { "node", false },
	click = { "selector", true }, type = { "text", true }, key = { "keystrokes", true },
	host_update = { "update", false }, run_event = { "event", false },
	seed_catalog = { "spec", false }, seed_run = { "spec", false },
	resolve_file_dialog = { "path", false },
	assert_visible = { "selector", true }, assert_present = { "selector", true },
	assert_hittable = { "selector", true }, assert_text = { "text", true },
}
local APP_ACTION_OPTS = { "composer_media", "agent_form", "issue_form", "external_package" }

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
	function app.screens() return call("screens") end
	for _, op in ipairs(APP_NO_ARG) do
		app[op] = function() return call(op) end
	end
	for op, spec in pairs(APP_ONE_ARG) do
		local key, as_str = spec[1], spec[2]
		app[op] = function(_, v) return call(op, { [key] = if as_str then tostring(v) else v }) end
	end
	for _, op in ipairs(APP_ACTION_OPTS) do
		app[op] = function(_, action, options)
			local args = table.clone(options or {})
			args.action = tostring(action)
			return call(op, args)
		end
	end
	function app:resize(width, height) return call("resize", { width = width, height = height }) end
	function app:desktop() return self:resize(1440, 900) end
	function app:phone() return self:resize(390, 844) end
	function app:click_xy(x, y) return call("click_xy", { x = x, y = y }) end
	function app:assert_inside(selector, container)
		return call("assert_inside", { selector = tostring(selector), container = tostring(container) })
	end
	function app:assert_route(expected)
		local got = self:route()
		if got ~= expected then
			error("expected route " .. tostring(expected) .. ", got " .. tostring(got), 2)
		end
	end
	return app
end

function heiko._run_screen(name)
	for _, screen in ipairs(screens) do
		if screen.name == name then
			local ok, why = pcall(screen.check, make_app())
			return { passed = ok, error = if ok then json.null else tostring(why) }
		end
	end
	return { passed = false, error = "there is no screen test " .. name }
end

function test.screen_property(name, check, opts)
	local app = make_app()
	test.property(name, function(draw)
		app:reset()
		check(draw, app)
	end, opts)
	heiko._mark_last_property_screen()
end

function test.screen_machine(name, spec, opts)
	local app = make_app()
	test.machine(name, {
		init = function(draw)
			app:reset()
			return spec.init(draw, app)
		end,
		rules = spec.rules, steps = spec.steps, invariant = spec.invariant,
	}, opts)
	heiko._mark_last_property_screen()
end

function heiko._run_fixtures()
	local made = array({})
	for _, fixture in ipairs(fixtures) do
		local ok, value = pcall(fixture.make)
		table.insert(made, {
			name = fixture.name,
			value = if ok then value else json.null,
			error = if ok then json.null else tostring(value),
		})
	end
	return made
end

return test
