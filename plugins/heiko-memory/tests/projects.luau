-- Project isolation & shared user scope on SQLite stores (`heiko.store` per
-- project and `heiko.store.app` for `user:`):
-- Every project (with 0, 1, or N repositories) has its own isolated SQLite
-- store, runs search their own project plus `user:`, and memories of another
-- project are never found, zoomed, forgotten, or listed.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen

local PROJECTS = { "empty", "alpha", "alpha-2", "beta" }
local REPOS = {
	empty = {},
	alpha = { "core" },
	["alpha-2"] = { "lib", "lib-docs" },
	beta = { "api", "user", "web" },
}

local function world()
	local w = {
		stores = {},
		app_store = {},
		notes = { you = {} },
		n = 0,
	}
	for _, project in ipairs(PROJECTS) do
		w.stores[project] = {}
		w.notes[project] = {}
	end
	return w
end

local function run_in(w, project, state)
	local names = REPOS[project]
	local all, listed, projects = {}, {}, {}
	for _, name in ipairs(names) do
		table.insert(all, { id = "id-" .. name, name = name, path = "/work/" .. name })
	end
	for _, each in ipairs(PROJECTS) do
		table.insert(projects, { id = each, name = "The " .. each })
		for _, name in ipairs(REPOS[each]) do
			table.insert(listed, { id = "id-" .. name, name = name, project = each, folder = "/work/" .. name })
		end
	end
	return t.run({
		project = project,
		project_name = "The " .. project,
		run_repos = all,
		project_repos = all,
		repos = listed,
		projects = projects,
		store = w.stores[project],
		stores = w.stores,
		app_store = w.app_store,
		state = state,
	})
end

local function sorted_keys(tbl)
	local out = {}
	for k in pairs(tbl) do
		table.insert(out, k)
	end
	table.sort(out)
	return out
end

local function expected(w, project, with_you)
	local out = {}
	for id, text in pairs(w.notes[project]) do
		out["#" .. id] = text
	end
	if with_you then
		for id, text in pairs(w.notes.you) do
			out["#user:" .. id] = text
		end
	end
	return out
end

local function write_mem(w, project, scope)
	w.n += 1
	local headline = "Keeps zanzibar " .. project .. " number " .. w.n
	local run = run_in(w, project)
	local _, saved = run:tool("memory_note", {
		text = headline,
		detail = "Detailed context for zanzibar " .. w.n,
		scope = scope,
	})
	local bucket = scope == "user" and "you" or project
	local bare_id = string.gsub(saved.id, "^user:", "")
	local want_id = scope == "user" and ("user:" .. bare_id) or bare_id
	t.equal(saved.id, want_id, "new memory id")
	t.equal(w.notes[bucket][bare_id], nil, "monotonic fresh id")
	w.notes[bucket][bare_id] = headline
	return bucket, bare_id
end

local function own_only(w, project)
	local run = run_in(w, project)
	local _, found = run:tool("memory_recall", { query = "zanzibar", limit = 50 })
	local got = {}
	for _, id in ipairs(found.ids) do
		local bare = string.sub(id, 2)
		if heiko.text.starts_with(bare, "user:") then
			got[id] = w.notes.you[string.sub(bare, 6)]
		else
			got[id] = w.notes[project][bare]
		end
	end
	t.equal(got, expected(w, project, true), "recall isolation in " .. project)

	local page_tree = run:page("notes", {})
	local want_count = #sorted_keys(w.notes[project])
	local data = run:project_data()
	t.equal(data.notes, want_count)
	t.equal(data.nav.detail, heiko.count.plural(want_count, "memory", "memories"))

	-- Check "All memories" tab lists every memory in `project` and zero from other projects.
	local tabs = t.ui.find(page_tree, "tabs")[1]
	local all_tab = tabs.tabs[2]
	local listed = {}
	for _, link in ipairs(t.ui.find(all_tab, "link")) do
		listed["#" .. link.to.params.note] = string.gsub(link.label, "^#%d+ · ", "")
	end
	t.equal(listed, expected(w, project, false), "page isolation in " .. project)
end

local function pick_memory(w, draw)
	local all = {}
	for _, project in ipairs(PROJECTS) do
		for _, id in ipairs(sorted_keys(w.notes[project])) do
			table.insert(all, { bucket = project, id = id })
		end
	end
	for _, id in ipairs(sorted_keys(w.notes.you)) do
		table.insert(all, { bucket = "you", id = id })
	end
	t.assume(#all > 0)
	return draw(g.sampled_from(all))
end

t.machine("each project's SQLite store holds only its own memories plus shared user memories", {
	init = world,
	steps = 14,
	rules = {
		writes = {
			weight = 4,
			run = function(w, draw)
				local project = draw(g.sampled_from(PROJECTS))
				write_mem(w, project, draw(g.sampled_from({ "project", "repository", "user" })))
			end,
		},
		zooms = {
			weight = 2,
			run = function(w, draw)
				local item = pick_memory(w, draw)
				local project = draw(g.sampled_from(PROJECTS))
				local run = run_in(w, project)
				local id = item.bucket == "you" and ("user:" .. item.id) or item.id
				local ok, zoomed = pcall(run.tool, run, "memory_zoom", { id = id })
				if item.bucket == "you" or item.bucket == project then
					t.equal(ok, true, id .. " zoom in " .. project .. ": " .. tostring(zoomed))
					t.contains(zoomed, w.notes[item.bucket][item.id])
				elseif ok then
					-- Only succeeds if `project` happened to also have an entry at the same integer index,
					-- and even then it MUST return `project`'s own entry, never `item.bucket`'s!
					t.equal(w.notes[project][item.id] ~= nil, true)
					t.contains(zoomed, w.notes[project][item.id])
					t.equal(string.find(zoomed, w.notes[item.bucket][item.id], 1, true), nil)
				end
			end,
		},
		opens = function(w, draw)
			local item = pick_memory(w, draw)
			t.assume(item.bucket ~= "you")
			local headline = w.notes[item.bucket][item.id]
			local run = run_in(w, item.bucket, {
				log = { { kind = "saved", calls = { { tool = "memory_note", details = { id = item.id, text = headline } } } } },
			})
			local to = t.ui.find(run:view().notes.m0.body, "link")[1].to
			t.equal(to.params.project, item.bucket)
			local open = run_in(w, item.bucket):page("notes", { note = to.params.note })
			t.equal(t.ui.find(open, "title")[1].text, headline)
		end,
	},
	invariant = function(w)
		for _, project in ipairs(PROJECTS) do
			own_only(w, project)
		end
	end,
}, { cases = 40 })

t.case("a 0-repo project has its own isolated SQLite memory store", function()
	local w = world()
	local _, id = write_mem(w, "empty", "project")
	local run = run_in(w, "empty")
	t.contains(run:tool("memory_zoom", { id = id }), w.notes.empty[id])
	t.equal(run:project_data().notes, 1)
end)

t.case("another project's memory is never leaked through recall, zoom, or pages", function()
	local w = world()
	local _, id = write_mem(w, "alpha", "project")
	local run = run_in(w, "alpha-2")
	t.equal(run:tool("memory_recall", { query = "zanzibar" }), "No memories match.")
	t.errors(function()
		run:tool("memory_zoom", { id = id })
	end, "beyond the memory")
	t.equal(run:project_data().notes, 0)
end)
