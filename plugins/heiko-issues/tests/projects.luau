-- Issues are a project's: what is filed, saved, linked, proposed,
-- confirmed or started in one project is never read or changed in
-- another, whatever repository of the project the run works in, and
-- whatever a run, an issue or a move is called there.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen

-- Ids where one starts with another, so a prefix is not mistaken for a
-- project.
local PROJECTS = { "alpha", "alpha-2", "beta" }
local REPOS = {
	alpha = { "core" },
	["alpha-2"] = { "core", "docs" },
	beta = { "api", "web", "infra" },
}
-- Runs are called the same in every project.
local RUNS = { "r1", "r2" }

-- The project a text was made in, by its tag.
local function tagged(text)
	return string.match(text, "tag:([%w%-]+):%d+")
end

-- A world of projects that share the host's stores, one database a
-- project; `filed` is the model: each project's issues, by id.
local function world()
	local w = { stores = {}, filed = {}, n = 0, started = {} }
	for _, project in ipairs(PROJECTS) do
		w.stores[project] = {}
		w.filed[project] = {}
		w.started[project] = {}
	end
	return w
end

-- The run `id` of `project`, whose home is its repository number `home`.
local function run_in(w, project, home, id)
	local names = REPOS[project]
	local repos, all = { { name = names[home] } }, {}
	for at, name in ipairs(names) do
		table.insert(all, { name = name })
		if at ~= home then
			table.insert(repos, { name = name })
		end
	end
	return t.run({
		id = id or "r1",
		project = project,
		run_repos = repos,
		project_repos = all,
		stores = w.stores,
		store = w.stores[project],
	})
end

-- Every other project's store, as it is now.
local function others(w, project)
	local out = {}
	for _, other in ipairs(PROJECTS) do
		if other ~= project then
			out[other] = json.decode(json.encode({ kept = w.stores[other] }))
		end
	end
	return out
end

local function sorted_ids(map)
	local out = {}
	for id in pairs(map) do
		table.insert(out, id)
	end
	table.sort(out)
	return out
end

-- The project the issue `id`, as `project` lists it, was made in: by
-- its title, or by what its run was asked while it has none.
local function tag_of(w, project, issue)
	if issue.title ~= "" then
		return tagged(issue.title)
	end
	local kept = w.stores[project]["issue/" .. issue.id]
	return kept and tagged(kept.description) or nil
end

-- What `project` lists and shows is what was filed in it, and nothing
-- filed in another.
local function own_only(w, project)
	local r = run_in(w, project, 1)
	local listed = {}
	for _, issue in ipairs(r:tool("issue_list", {}).issues) do
		listed[issue.id] = true
		t.equal(tag_of(w, project, issue), project, "an issue listed in " .. project)
	end
	t.equal(sorted_ids(listed), sorted_ids(w.filed[project]), "the issues of " .. project)
	for key, kept in pairs(w.stores[project]) do
		if string.sub(key, 1, 6) == "issue/" then
			t.equal(tag_of(w, project, kept), project, "an issue kept in " .. project)
			for _, link in ipairs(kept.links or {}) do
				t.equal(w.filed[project][link.id] ~= nil, true, "a link in " .. project .. " to " .. link.id)
			end
		end
	end
	local data = r:project_data()
	-- The book heiko draws the board from lists them all, and no other.
	local booked = {}
	for _, issue in ipairs(data.issues.issues) do
		booked[issue.id] = true
		t.equal(tag_of(w, project, issue), project, "an issue on the board of " .. project)
		for _, run in ipairs(issue.runs) do
			t.equal(w.started[project][run] ~= nil, true, "the run " .. run .. " started in " .. project)
		end
	end
	t.equal(sorted_ids(booked), sorted_ids(w.filed[project]), "the board of " .. project)
	for _, move in ipairs(data.issues.moves) do
		t.equal(w.filed[project][move.issue] ~= nil, true, "a move of " .. project .. " is of its issue")
	end
	for _, view in ipairs({ "graph", "beads" }) do
		for of in string.gmatch(json.encode(r:page("board", { view = view })), "tag:([%w%-]+):%d+") do
			t.equal(of, project, "the " .. view .. " of " .. project)
		end
	end
end

local function a_run(draw)
	local project = draw(g.sampled_from(PROJECTS))
	return project, draw(g.integers({ min = 1, max = #REPOS[project] })), draw(g.sampled_from(RUNS))
end

-- An issue of any project: `{ project, id }`.
local function an_issue(w, draw)
	local all = {}
	for _, project in ipairs(PROJECTS) do
		for _, id in ipairs(sorted_ids(w.filed[project])) do
			table.insert(all, { project = project, id = id })
		end
	end
	t.assume(#all > 0)
	return draw(g.sampled_from(all))
end

-- Does `change` in a run of some project to an issue of any: it is
-- refused when the issue is not that project's, and changes no other
-- project either way.
local function changes(change)
	return function(w, draw)
		local issue = an_issue(w, draw)
		local project, home, id = a_run(draw)
		local before = others(w, project)
		local ok, why = pcall(change, run_in(w, project, home, id), issue.id, w, draw, project)
		if w.filed[project][issue.id] == nil then
			t.equal(ok, false, issue.id .. " of " .. issue.project .. " is not an issue of " .. project)
			t.contains(tostring(why), "there is no issue " .. issue.id)
		end
		t.equal(others(w, project), before)
	end
end

t.machine("what a project files never shows or changes in another", {
	init = world,
	steps = 30,
	rules = {
		files = {
			weight = 3,
			run = function(w, draw)
				local project, home, id = a_run(draw)
				local before = others(w, project)
				w.n += 1
				local title = "Fix tag:" .. project .. ":" .. w.n
				local r = run_in(w, project, home, id)
				r:at("2026-01-05T09:00:" .. string.format("%02d", w.n % 60) .. "Z")
				local filed = r:tool("issue_create", { title = title }).issue
				t.equal(w.filed[project][filed.id], nil, "a new id in " .. project)
				w.filed[project][filed.id] = title
				t.equal(others(w, project), before)
			end,
		},
		saves = function(w, draw)
			local project, home, id = a_run(draw)
			local before = others(w, project)
			w.n += 1
			local title = "Save tag:" .. project .. ":" .. w.n
			local r = run_in(w, project, home, id)
			r:at("2026-01-05T10:00:" .. string.format("%02d", w.n % 60) .. "Z")
			r:action("save", { text = title })
			for _, issue in ipairs(r:project_data().issues.issues) do
				w.filed[project][issue.id] = w.filed[project][issue.id] or issue.title
			end
			t.equal(others(w, project), before)
		end,
		-- heiko tells a project of a run on an issue of any: one that is
		-- not the project's is no issue there, so the run makes its own,
		-- in its own project.
		run_starts = function(w, draw)
			local issue = an_issue(w, draw)
			local project, home, id = a_run(draw)
			local before = others(w, project)
			w.n += 1
			local run = id .. "-" .. draw(g.integers({ min = 1, max = 3 }))
			local r = run_in(w, project, home, id)
			r:at("2026-01-05T11:00:" .. string.format("%02d", w.n % 60) .. "Z")
			local got = r:started({ run = run, issue = issue.id, text = "Run tag:" .. project .. ":" .. w.n })
			local had = w.started[project][run]
			if had ~= nil then
				t.equal(got, had, "a run told of twice in " .. project)
			elseif w.filed[project][issue.id] ~= nil then
				t.equal(got, issue.id)
			else
				t.equal(w.filed[project][got], nil, "its own issue, new in " .. project)
				w.filed[project][got] = "Run tag:" .. project .. ":" .. w.n
			end
			w.started[project][run] = got
			t.equal(others(w, project), before)
		end,
		lands = function(w, draw)
			local project, home, id = a_run(draw)
			local before = others(w, project)
			run_in(w, project, home, id):landed({ run = id .. "-" .. draw(g.integers({ min = 1, max = 3 })), repos = REPOS[project] })
			t.equal(others(w, project), before)
		end,
		shows = changes(function(r, id, w, _, project)
			t.equal(r:tool("issue_show", { id = id }).issue.title, w.filed[project][id])
		end),
		comments = changes(function(r, id)
			r:tool("issue_comment", { id = id, text = "seen" })
		end),
		proposes = changes(function(r, id, _, draw)
			r:tool("issue_propose", { id = id, to = draw(g.sampled_from({ "to_land", "done", "blocked" })), reason = "because" })
		end),
		-- Moves are numbered in each project from one: a move's id says
		-- nothing of another project's.
		answers = function(w, draw)
			local project, home, id = a_run(draw)
			local before = others(w, project)
			local r = run_in(w, project, home, id)
			local n = draw(g.integers({ min = 1, max = 4 }))
			r:action(draw(g.sampled_from({ "confirm", "refuse" })), { move = "mv-" .. n })
			t.equal(others(w, project), before)
		end,
		links = function(w, draw)
			-- From an issue of the run's project to one of any.
			local project, home, id = a_run(draw)
			local own = sorted_ids(w.filed[project])
			t.assume(#own > 0)
			local from = draw(g.sampled_from(own))
			local to = an_issue(w, draw)
			t.assume(to.id ~= from)
			local before = others(w, project)
			local ok = pcall(function()
				run_in(w, project, home, id):tool("issue_link", { id = from, kind = "related", on = to.id })
			end)
			if w.filed[project][to.id] == nil then
				t.equal(ok, false, "a link from " .. project .. " to an issue of " .. to.project)
			end
			t.equal(others(w, project), before)
		end,
		starts = function(w, draw)
			-- The board starts a chat on an issue: in its own project, in
			-- the home of the run it was asked from.
			local project, home, id = a_run(draw)
			local own = sorted_ids(w.filed[project])
			t.assume(#own > 0)
			local before = others(w, project)
			local r = run_in(w, project, home, id)
			r:action("start", { issue = draw(g.sampled_from(own)) })
			for _, chat in ipairs(r.chats) do
				t.equal(w.filed[project][chat.issue] ~= nil, true, "a run on an issue of " .. project)
				t.equal(chat.project, project)
				t.equal(chat.repo, REPOS[project][home])
				t.equal(tagged(chat.text), project)
			end
			t.equal(others(w, project), before)
		end,
		run_ends = function(w, draw)
			local project, home, id = a_run(draw)
			local before = others(w, project)
			run_in(w, project, home, id):run_end({ stop = "Stop", text = "done" })
			t.equal(others(w, project), before)
		end,
		recovers = function(w, draw)
			-- As heiko starts, with the runs it found cut off.
			local project, home = a_run(draw)
			local before = others(w, project)
			local own = json.encode(run_in(w, project, home):project_data().issues)
			run_in(w, project, home):recover({ runs = RUNS })
			t.equal(json.encode(run_in(w, project, home):project_data().issues), own, "nothing moves in " .. project)
			t.equal(others(w, project), before)
		end,
	},
	invariant = function(w)
		for _, project in ipairs(PROJECTS) do
			own_only(w, project)
		end
	end,
}, { cases = 50 })

t.case("an issue filed in one project is not in another", function()
	local w = world()
	local id = run_in(w, "alpha", 1):tool("issue_create", { title = "Fix tag:alpha:1" }).issue.id
	t.equal(#run_in(w, "alpha", 1):tool("issue_list", {}).issues, 1)
	for _, other in ipairs({ "alpha-2", "beta" }) do
		local r = run_in(w, other, 1)
		t.equal(#r:tool("issue_list", {}).issues, 0)
		t.equal(r:project_data().ready, 0)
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

t.case("a project's issues are the same from each of its repositories", function()
	local w = world()
	local id = run_in(w, "beta", 2):tool("issue_create", { title = "Fix tag:beta:1" }).issue.id
	for home = 1, 3 do
		t.equal(run_in(w, "beta", home):tool("issue_show", { id = id }).issue.title, "Fix tag:beta:1")
	end
end)

t.case("an issue links only to an issue of its own project", function()
	local w = world()
	local a = run_in(w, "alpha", 1):tool("issue_create", { title = "Fix tag:alpha:1" }).issue.id
	local b = run_in(w, "beta", 1):tool("issue_create", { title = "Fix tag:beta:2" }).issue.id
	t.errors(function()
		run_in(w, "alpha", 1):tool("issue_link", { id = a, kind = "related", on = b })
	end, "there is no issue " .. b)
	t.equal(run_in(w, "alpha", 1):tool("issue_show", { id = a }).issue.links, {})
end)

t.case("a run of the same name in two projects is each project's own", function()
	local w = world()
	local a = run_in(w, "alpha", 1, "r1"):started({ run = "r1", text = "Fix tag:alpha:1" })
	local b = run_in(w, "beta", 3, "r1"):started({ run = "r1", text = "Fix tag:beta:2" })
	-- Its end, and its landing, propose in its own project only.
	run_in(w, "alpha", 1, "r1"):run_end({ stop = "Stop", text = "done" })
	t.equal(#run_in(w, "alpha", 1):project_data().issues.moves, 1)
	t.equal(#run_in(w, "beta", 1):project_data().issues.moves, 0)
	run_in(w, "beta", 2, "r1"):landed({ run = "r1", repos = { "api" } })
	local move = run_in(w, "beta", 1):project_data().issues.moves[1]
	t.equal({ move.issue, move.to }, { b, "done" })
	-- A move's id is its project's: both are mv-1, and confirming one
	-- leaves the other waiting.
	t.equal(run_in(w, "alpha", 1):project_data().issues.moves[1].id, move.id)
	run_in(w, "beta", 1):action("confirm", { move = move.id })
	t.equal(run_in(w, "beta", 1):tool("issue_show", { id = b }).issue.column, "done")
	t.equal(run_in(w, "alpha", 1):tool("issue_show", { id = a }).issue.column, "in_progress")
	t.equal(#run_in(w, "alpha", 1):project_data().issues.moves, 1)
	-- An issue of another project is no issue here: the run makes its own.
	local made = run_in(w, "alpha-2", 1, "r2"):started({ run = "r2", issue = b, text = "Fix tag:alpha-2:3" })
	t.equal(made ~= b, true)
	t.equal(run_in(w, "beta", 1):tool("issue_show", { id = b }).issue.runs, { "r1" })
end)

t.case("the board starts a chat in its project, in the run's home", function()
	local w = world()
	local id = run_in(w, "beta", 1):tool("issue_create", { title = "Fix tag:beta:1" }).issue.id
	local r = run_in(w, "beta", 2)
	r:action("start", { issue = id })
	t.equal(#r.chats, 1)
	t.equal(r.chats[1].issue, id)
	t.equal(r.chats[1].project, "beta")
	t.equal(r.chats[1].repo, "web")
	t.equal(w.stores.alpha, {})
end)
