-- Workspace isolation & shared user scope on SQLite stores (`heiko.store` per
-- workspace and `heiko.store.app` for `user:`):
-- Every owner has its own isolated SQLite
-- store, runs search their own workspace plus `user:`, and memories of another
-- workspace are never found, zoomed, forgotten, or listed.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen

local OWNERS = { "ceo", "empty", "alpha", "alpha-2", "beta" }
local function world()
	local w = {
		stores = {},
		app_store = {},
		notes = { you = {} },
		n = 0,
	}
	for _, owner in ipairs(OWNERS) do
		w.stores[owner] = {}
		w.notes[owner] = {}
	end
	return w
end

local function run_in(w, owner, state)
	return t.run({
		owner = owner,
		owner_name = if owner == "ceo" then owner else "The " .. owner,
		store = w.stores[owner],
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

local function expected(w, owner, with_you)
	local out = {}
	for id, text in pairs(w.notes[owner]) do
		out["#" .. id] = text
	end
	if with_you then
		for id, text in pairs(w.notes.you) do
			out["#user:" .. id] = text
		end
	end
	return out
end

local function write_mem(w, owner, scope)
	w.n += 1
	local headline = "Keeps zanzibar " .. owner .. " number " .. w.n
	local run = run_in(w, owner)
	local _, saved = run:tool("memory_note", {
		text = headline,
		detail = "Detailed context for zanzibar " .. w.n,
		scope = scope,
	})
	local bucket = scope == "user" and "you" or owner
	local bare_id = string.gsub(saved.id, "^user:", "")
	local want_id = scope == "user" and ("user:" .. bare_id) or bare_id
	t.equal(saved.id, want_id, "new memory id")
	t.equal(w.notes[bucket][bare_id], nil, "monotonic fresh id")
	w.notes[bucket][bare_id] = headline
	return bucket, bare_id
end

local function own_only(w, owner)
	local run = run_in(w, owner)
	local _, found = run:tool("memory_recall", { query = "zanzibar", limit = 50 })
	local got = {}
	for _, id in ipairs(found.ids) do
		local bare = string.sub(id, 2)
		if heiko.text.starts_with(bare, "user:") then
			got[id] = w.notes.you[string.sub(bare, 6)]
		else
			got[id] = w.notes[owner][bare]
		end
	end
	t.equal(got, expected(w, owner, true), "recall isolation in " .. owner)

	local page_tree = run:page("notes", {})
	local want_count = #sorted_keys(w.notes[owner])
	local data = run:owner_data()
	t.equal(data.notes, want_count)
	t.equal(data.nav.detail, heiko.count.plural(want_count, "memory", "memories"))

	-- Check "All memories" tab lists every memory in `owner` and zero from other workspaces.
	local tabs = t.ui.find(page_tree, "tabs")[1]
	local all_tab = tabs.tabs[2]
	local listed = {}
	for _, note in ipairs(t.ui.find(all_tab, "note")) do
		listed["#" .. note.to.params.note] = string.gsub(note.title, "^#%d+ · ", "")
	end
	t.equal(listed, expected(w, owner, false), "page isolation in " .. owner)
end

local function pick_memory(w, draw)
	local all = {}
	for _, owner in ipairs(OWNERS) do
		for _, id in ipairs(sorted_keys(w.notes[owner])) do
			table.insert(all, { bucket = owner, id = id })
		end
	end
	for _, id in ipairs(sorted_keys(w.notes.you)) do
		table.insert(all, { bucket = "you", id = id })
	end
	t.assume(#all > 0)
	return draw(g.sampled_from(all))
end

t.machine("each workspace's SQLite store holds only its own memories plus shared user memories", {
	init = world,
	steps = 14,
	rules = {
		writes = {
			weight = 4,
			run = function(w, draw)
				local owner = draw(g.sampled_from(OWNERS))
				local scope = draw(g.sampled_from({ "owner", "user" }))
				if scope == "user" and owner ~= "ceo" then
					t.errors(function() write_mem(w, owner, scope) end, "read-only")
				else
					write_mem(w, owner, scope)
				end
			end,
		},
		zooms = {
			weight = 2,
			run = function(w, draw)
				local item = pick_memory(w, draw)
				local owner = draw(g.sampled_from(OWNERS))
				local run = run_in(w, owner)
				local id = item.bucket == "you" and ("user:" .. item.id) or item.id
				local ok, zoomed = pcall(run.tool, run, "memory_zoom", { id = id })
				if item.bucket == "you" or item.bucket == owner then
					t.equal(ok, true, id .. " zoom in " .. owner .. ": " .. tostring(zoomed))
					t.contains(zoomed, w.notes[item.bucket][item.id])
				elseif ok then
					-- Only succeeds if `owner` happened to also have an entry at the same integer index,
					-- and even then it MUST return `owner`'s own entry, never `item.bucket`'s!
					t.equal(w.notes[owner][item.id] ~= nil, true)
					t.contains(zoomed, w.notes[owner][item.id])
					t.equal(string.find(zoomed, w.notes[item.bucket][item.id], 1, true), nil)
				end
			end,
		},
		opens = function(w, draw)
			local item = pick_memory(w, draw)
			t.assume(item.bucket ~= "you")
			local headline = w.notes[item.bucket][item.id]
			local run = run_in(w, item.bucket, {
				log = { { kind = "saved", notes = { { id = item.id, text = headline } } } },
			})
			local to = t.ui.find(run:view().notes.m0.body, "link")[1].to
			t.equal(to.params.owner, item.bucket)
			local open = run_in(w, item.bucket):page("notes", { note = to.params.note })
			t.equal(t.ui.find(open, "title")[1].text, headline)
		end,
	},
	invariant = function(w)
		for _, owner in ipairs(OWNERS) do
			own_only(w, owner)
		end
	end,
}, { cases = 40 })

t.case("a 0-repo owner has its own isolated SQLite memory store", function()
	local w = world()
	local _, id = write_mem(w, "empty", "owner")
	local run = run_in(w, "empty")
	t.contains(run:tool("memory_zoom", { id = id }), w.notes.empty[id])
	t.equal(run:owner_data().notes, 1)
end)

t.case("another workspace's memory is never leaked through recall, zoom, or pages", function()
	local w = world()
	local _, id = write_mem(w, "alpha", "owner")
	local run = run_in(w, "alpha-2")
	t.equal(run:tool("memory_recall", { query = "zanzibar" }), "No memories match.")
	t.errors(function()
		run:tool("memory_zoom", { id = id })
	end, "beyond the memory")
	t.equal(run:owner_data().notes, 0)
end)
