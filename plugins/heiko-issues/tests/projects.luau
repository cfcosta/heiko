-- Issues are a workspace's: what is filed, saved, linked, proposed,
-- confirmed or started in one workspace is never read or changed in
-- another, whatever repository of the workspace the run works in, and
-- whatever a run, an issue or a move is called there.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local graph = require("graph")
local H = require("test_helpers")
local sorted_ids = graph.ids

-- Ids where one starts with another, so a prefix is not mistaken for a
-- owner.
local OWNERS = { "alpha", "alpha-2", "beta" }
local REPOS = {
	alpha = { "core" },
	["alpha-2"] = { "core", "docs" },
	beta = { "api", "web", "infra" },
}
-- Runs are called the same in every workspace.
local RUNS = { "r1", "r2" }

-- The workspace a text was made in, by its tag.
local function tagged(text)
	return string.match(text, "tag:([%w%-]+):%d+")
end

-- A world of owners that share the host's stores, one database a
-- owner; `filed` is the model: each workspace's issues, by id.
local function world()
	local w = { stores = {}, filed = {}, n = 0, started = {} }
	for _, owner in ipairs(OWNERS) do
		w.stores[owner] = {}
		w.filed[owner] = {}
		w.started[owner] = {}
	end
	return w
end

-- The run `id` of `owner`, whose home is its repository number `home`.
local function run_in(w, owner, home, id)
	return t.run({
		id = id or "r1",
		owner = owner,
		checkout = { name = REPOS[owner][home] },
		stores = w.stores,
		store = w.stores[owner],
	})
end

-- Every other workspace's store, as it is now.
local function others(w, owner)
	local out = {}
	for _, other in ipairs(OWNERS) do
		if other ~= owner then
			out[other] = H.clone_json({ kept = w.stores[other] })
		end
	end
	return out
end

-- The workspace the issue `id`, as `owner` lists it, was made in: by
-- its title, or by what its run was asked while it has none.
local function tag_of(w, owner, issue)
	if issue.title ~= "" then
		return tagged(issue.title)
	end
	local kept = w.stores[owner]["issue/" .. issue.id]
	return kept and tagged(kept.description) or nil
end

-- What `owner` lists and shows is what was filed in it, and nothing
-- filed in another.
local function own_only(w, owner)
	local r = run_in(w, owner, 1)
	local listed = {}
	for _, issue in ipairs(r:tool("issue_list", {}).issues) do
		listed[issue.id] = true
		t.equal(tag_of(w, owner, issue), owner, "an issue listed in " .. owner)
	end
	t.equal(sorted_ids(listed), sorted_ids(w.filed[owner]), "the issues of " .. owner)
	for key, kept in pairs(w.stores[owner]) do
		if string.sub(key, 1, 6) == "issue/" then
			t.equal(tag_of(w, owner, kept), owner, "an issue kept in " .. owner)
			for _, link in ipairs(kept.links or {}) do
				t.equal(w.filed[owner][link.id] ~= nil, true, "a link in " .. owner .. " to " .. link.id)
			end
		end
	end
	local data = r:owner_data()
	-- The book heiko draws the board from lists them all, and no other.
	local booked = {}
	for _, issue in ipairs(data.issues.issues) do
		booked[issue.id] = true
		t.equal(tag_of(w, owner, issue), owner, "an issue on the board of " .. owner)
		for _, run in ipairs(issue.runs) do
			t.equal(w.started[owner][run] ~= nil, true, "the run " .. run .. " started in " .. owner)
		end
	end
	t.equal(sorted_ids(booked), sorted_ids(w.filed[owner]), "the board of " .. owner)
	for _, move in ipairs(data.issues.moves) do
		t.equal(w.filed[owner][move.issue] ~= nil, true, "a move of " .. owner .. " is of its issue")
	end
	for _, view in ipairs({ "graph" }) do
		for of in string.gmatch(json.encode(r:page("board", { view = view })), "tag:([%w%-]+):%d+") do
			t.equal(of, owner, "the " .. view .. " of " .. owner)
		end
	end
end

local function a_run(draw)
	local owner = draw(g.sampled_from(OWNERS))
	return owner, draw(g.integers({ min = 1, max = #REPOS[owner] })), draw(g.sampled_from(RUNS))
end

-- An issue of any owner: `{ owner, id }`.
local function an_issue(w, draw)
	local all = {}
	for _, owner in ipairs(OWNERS) do
		for _, id in ipairs(sorted_ids(w.filed[owner])) do
			table.insert(all, { owner = owner, id = id })
		end
	end
	t.assume(#all > 0)
	return draw(g.sampled_from(all))
end

-- Does `change` in a run of some owner to an issue of any: it is
-- refused when the issue is not that owner's, and changes no other
-- owner either way.
local function changes(change)
	return function(w, draw)
		local issue = an_issue(w, draw)
		local owner, home, id = a_run(draw)
		local before = others(w, owner)
		local ok, why = pcall(change, run_in(w, owner, home, id), issue.id, w, draw, owner)
		if w.filed[owner][issue.id] == nil then
			t.equal(ok, false, issue.id .. " of " .. issue.owner .. " is not an issue of " .. owner)
			t.contains(tostring(why), "there is no issue " .. issue.id)
		end
		t.equal(others(w, owner), before)
	end
end

-- Runs `f(w, draw, owner, home, id, r)` in a drawn run, verifying
-- that no other workspace's store changes.
local function isolated(f)
	return function(w, draw)
		local owner, home, id = a_run(draw)
		local before = others(w, owner)
		f(w, draw, owner, home, id, run_in(w, owner, home, id))
		t.equal(others(w, owner), before)
	end
end

t.machine("what a workspace files never shows or changes in another", {
	init = world,
	steps = 30,
	rules = {
		files = {
			weight = 3,
			run = isolated(function(w, _, owner, _, _, r)
				w.n += 1
				local title = "Fix tag:" .. owner .. ":" .. w.n
				r:at("2026-01-05T09:00:" .. string.format("%02d", w.n % 60) .. "Z")
				local filed = r:tool("issue_create", { title = title }).issue
				t.equal(w.filed[owner][filed.id], nil, "a new id in " .. owner)
				w.filed[owner][filed.id] = title
			end),
		},
		saves = isolated(function(w, _, owner, _, _, r)
			w.n += 1
			local title = "Save tag:" .. owner .. ":" .. w.n
			r:at("2026-01-05T10:00:" .. string.format("%02d", w.n % 60) .. "Z")
			r:action("save", { text = title })
			for _, issue in ipairs(r:owner_data().issues.issues) do
				w.filed[owner][issue.id] = w.filed[owner][issue.id] or issue.title
			end
		end),
		-- heiko tells a workspace of a run on an issue of any: one that is
		-- not the workspace's is no issue there, so the run has none.
		run_starts = function(w, draw)
			local issue = an_issue(w, draw)
			local owner, home, id = a_run(draw)
			local before = others(w, owner)
			w.n += 1
			local run = id .. "-" .. draw(g.integers({ min = 1, max = 3 }))
			local r = run_in(w, owner, home, id)
			r:at("2026-01-05T11:00:" .. string.format("%02d", w.n % 60) .. "Z")
			local got = r:started({ run = run, issue = issue.id, text = "Run tag:" .. owner .. ":" .. w.n })
			local had = w.started[owner][run]
			if had ~= nil then
				t.equal(got, had, "a run told of twice in " .. owner)
			elseif w.filed[owner][issue.id] ~= nil then
				t.equal(got, issue.id)
			else
				t.equal(got, nil, "no issue of " .. owner)
			end
			w.started[owner][run] = got
			t.equal(others(w, owner), before)
		end,
		bookmarks = isolated(function(_, draw, owner, _, id, r)
			H.bookmark(r, id .. "-" .. draw(g.integers({ min = 1, max = 3 })), REPOS[owner][1])
		end),
		shows = changes(function(r, id, w, _, owner)
			t.equal(r:tool("issue_show", { id = id }).issue.title, w.filed[owner][id])
		end),
		comments = changes(function(r, id)
			r:tool("issue_comment", { id = id, text = "seen" })
		end),
		proposes = changes(function(r, id, _, draw)
			r:tool("issue_propose", { id = id, to = draw(g.sampled_from({ "in_review", "done", "blocked" })), reason = "because" })
		end),
		-- Moves are numbered in each workspace from one: a move's id says
		-- nothing of another workspace's.
		answers = isolated(function(_, draw, _, _, _, r)
			local n = draw(g.integers({ min = 1, max = 4 }))
			r:action(draw(g.sampled_from({ "confirm", "refuse" })), { move = "mv-" .. n })
		end),
		links = function(w, draw)
			-- From an issue of the run's owner to one of any.
			local owner, home, id = a_run(draw)
			local own = sorted_ids(w.filed[owner])
			t.assume(#own > 0)
			local from = draw(g.sampled_from(own))
			local to = an_issue(w, draw)
			t.assume(to.id ~= from)
			local before = others(w, owner)
			local ok = pcall(function()
				run_in(w, owner, home, id):tool("issue_link", { id = from, kind = "related", on = to.id })
			end)
			if w.filed[owner][to.id] == nil then
				t.equal(ok, false, "a link from " .. owner .. " to an issue of " .. to.owner)
			end
			t.equal(others(w, owner), before)
		end,
		starts = isolated(function(w, draw, owner, home, _, r)
			-- Only this board owns the new chat.
			local own = sorted_ids(w.filed[owner])
			t.assume(#own > 0)
			r:action("start", { issue = draw(g.sampled_from(own)) })
			for _, chat in ipairs(r.chats) do
				t.equal(w.filed[owner][chat.issue] ~= nil, true, "a run on an issue of " .. owner)
				t.equal(chat.owner, owner)
				t.equal(chat.repo, nil)
				t.equal(tagged(chat.text), owner)
			end
		end),
		run_ends = isolated(function(_, _, _, _, _, r)
			r:run_end({ stop = "Stop", text = "done" })
		end),
		recovers = isolated(function(w, _, owner, home)
			-- As heiko starts, with the runs it found cut off.
			local own = json.encode(run_in(w, owner, home):owner_data().issues)
			run_in(w, owner, home):recover({ runs = RUNS })
			t.equal(json.encode(run_in(w, owner, home):owner_data().issues), own, "nothing moves in " .. owner)
		end),
	},
	invariant = function(w)
		for _, owner in ipairs(OWNERS) do
			own_only(w, owner)
		end
	end,
}, { cases = 50 })

t.case("an issue filed in one workspace is not in another", function()
	local w = world()
	local id = run_in(w, "alpha", 1):tool("issue_create", { title = "Fix tag:alpha:1" }).issue.id
	t.equal(#run_in(w, "alpha", 1):tool("issue_list", {}).issues, 1)
	for _, other in ipairs({ "alpha-2", "beta" }) do
		local r = run_in(w, other, 1)
		t.equal(#r:tool("issue_list", {}).issues, 0)
		t.equal(r:owner_data().ready, 0)
		t.errors(function()
			r:tool("issue_show", { id = id })
		end, "there is no issue " .. id)
		t.errors(function()
			r:tool("issue_propose", { id = id, to = "done", reason = "done" })
		end, "there is no issue " .. id)
		t.errors(function()
			r:action("start", { issue = id })
		end, "there is no issue " .. id)
		t.equal(#r.chats, 0)
		t.equal(w.stores[other], {})
	end
end)

t.case("a workspace's issues are the same from each of its repositories", function()
	local w = world()
	local id = run_in(w, "beta", 2):tool("issue_create", { title = "Fix tag:beta:1" }).issue.id
	for home = 1, 3 do
		t.equal(run_in(w, "beta", home):tool("issue_show", { id = id }).issue.title, "Fix tag:beta:1")
	end
end)

t.case("an issue links only to an issue of its own workspace", function()
	local w = world()
	local a = run_in(w, "alpha", 1):tool("issue_create", { title = "Fix tag:alpha:1" }).issue.id
	local b = run_in(w, "beta", 1):tool("issue_create", { title = "Fix tag:beta:2" }).issue.id
	t.errors(function()
		run_in(w, "alpha", 1):tool("issue_link", { id = a, kind = "related", on = b })
	end, "there is no issue " .. b)
	t.equal(run_in(w, "alpha", 1):tool("issue_show", { id = a }).issue.links, {})
end)

t.case("a run of the same name in two owners is each workspace's own", function()
	local w = world()
	local a = run_in(w, "alpha", 1, "r1"):tool("issue_open", { title = "Fix tag:alpha:1" }).issue.id
	local b = run_in(w, "beta", 3, "r1"):tool("issue_open", { title = "Fix tag:beta:2" }).issue.id
	-- Its end, and its landing, propose in its own workspace only.
	run_in(w, "alpha", 1, "r1"):run_end({ stop = "Stop", text = "done" })
	t.equal(#run_in(w, "alpha", 1):owner_data().issues.moves, 1)
	t.equal(#run_in(w, "beta", 1):owner_data().issues.moves, 0)
	H.bookmark(run_in(w, "beta", 2, "r1"), "r1", "api")
	local move = run_in(w, "beta", 1):owner_data().issues.moves[1]
	t.equal({ move.issue, move.to }, { b, "done" })
	-- A move's id is its workspace's: both are mv-1, and confirming one
	-- leaves the other waiting.
	t.equal(run_in(w, "alpha", 1):owner_data().issues.moves[1].id, move.id)
	run_in(w, "beta", 1):action("confirm", { move = move.id })
	t.equal(run_in(w, "beta", 1):tool("issue_show", { id = b }).issue.column, "done")
	t.equal(run_in(w, "alpha", 1):tool("issue_show", { id = a }).issue.column, "in_progress")
	t.equal(#run_in(w, "alpha", 1):owner_data().issues.moves, 1)
	-- An issue of another workspace is no issue here: the run has none.
	t.equal(run_in(w, "alpha-2", 1, "r2"):started({ run = "r2", issue = b, text = "Fix tag:alpha-2:3" }), nil)
	t.equal(run_in(w, "beta", 1):tool("issue_show", { id = b }).issue.runs, { "r1" })
end)

t.case("the board starts a chat without borrowing the current checkout", function()
	local w = world()
	local id = run_in(w, "beta", 1):tool("issue_create", { title = "Fix tag:beta:1" }).issue.id
	local r = run_in(w, "beta", 2)
	r:action("start", { issue = id })
	t.equal(#r.chats, 1)
	t.equal(r.chats[1].issue, id)
	t.equal(r.chats[1].owner, "beta")
	t.equal(r.chats[1].repo, nil)
	t.equal(w.stores.alpha, {})
end)
