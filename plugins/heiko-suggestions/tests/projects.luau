-- Suggestions are a project's: what a run in one project ends with is
-- asked, kept, shown, taken and dismissed there, and never in another,
-- whatever repository of the project the run works in.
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

local function tag(project, n)
	return "tag:" .. project .. ":" .. n
end

-- The project a text was made in, by its tag.
local function tagged(text)
	return string.match(text, "tag:([%w%-]+):%d+")
end

-- A world of projects that share the host's stores, one database a
-- project.
local function world()
	local stores = {}
	for _, project in ipairs(PROJECTS) do
		stores[project] = {}
	end
	-- `ended`: how many runs ended in each; `waiting` and `answered`: the
	-- run each one's request, and its last answer, is about.
	return { stores = stores, ended = {}, waiting = {}, answered = {}, asked = 0 }
end

-- A run of `project` whose home is its repository number `home`, that
-- last asked for `n`. The model answers with the tag of what it was
-- asked about.
local function run_in(w, project, home, n)
	local names = REPOS[project]
	local repos, all = { { name = names[home] } }, {}
	for at, name in ipairs(names) do
		table.insert(all, { name = name })
		if at ~= home then
			table.insert(repos, { name = name })
		end
	end
	return t.run({
		project = project,
		run_repos = repos,
		project_repos = all,
		stores = w.stores,
		store = w.stores[project],
		models = { { id = "gpt-6-luna", family = "luna" } },
		transcript = array({
			{ role = "user", text = "work on " .. tag(project, n or 0) },
			{ role = "assistant", text = "Done." },
		}),
		infer = function(args)
			w.asked += 1
			local about = string.match(args.task, "<ask>\nwork on (tag:[%w%-]+:%d+)")
			return {
				ok = true,
				value = {
					suggestions = {
						{ title = "First " .. about .. " " .. w.asked, prompt = "Do the first of " .. about .. " " .. w.asked, why = "w" },
						{ title = "Then " .. about .. " " .. w.asked, prompt = "Do the next of " .. about .. " " .. w.asked, why = "w" },
					},
				},
			}
		end,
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

-- What `project` shows holds nothing made in another.
local function own_only(w, project)
	local r = run_in(w, project, 1)
	for _, s in ipairs(w.stores[project].suggestions or {}) do
		t.equal(tagged(s.title), project, "a suggestion kept in " .. project)
		t.equal(tagged(s.prompt), project)
	end
	local request = w.stores[project].request
	if request ~= nil then
		t.equal(tagged(request.digest.asks[1]), project, "the request kept in " .. project)
	end
	local data = r:project_data()
	if data.composer ~= nil then
		t.equal(tagged(data.composer.placeholder), project, "the composer of " .. project)
	end
	local shown = 0
	for of in string.gmatch(json.encode(r:page("suggested", {})), "tag:([%w%-]+):%d+") do
		t.equal(of, project, "the page of " .. project)
		shown += 1
	end
	if data.composer ~= nil then
		t.equal(shown > 0, true, "the page of " .. project .. " lists what the composer says")
	end
	if not w.ended[project] then
		t.equal(w.stores[project], {}, project .. " had no run")
		t.equal(data.composer, nil)
	end
end

local function a_project(draw)
	local project = draw(g.sampled_from(PROJECTS))
	return project, draw(g.integers({ min = 1, max = #REPOS[project] }))
end

-- A pending suggestion of `project`, if it has one.
local function a_pending(w, project, draw)
	local pending = {}
	for _, s in ipairs(w.stores[project].suggestions or {}) do
		if s.status == "pending" then
			table.insert(pending, s)
		end
	end
	t.assume(#pending > 0)
	return draw(g.sampled_from(pending))
end

t.machine("what a project is suggested never shows in another", {
	init = world,
	rules = {
		run_ends = function(w, draw)
			local project, home = a_project(draw)
			local before = others(w, project)
			w.ended[project] = (w.ended[project] or 0) + 1
			w.waiting[project] = w.ended[project]
			run_in(w, project, home, w.ended[project]):run_end({ stop = "Stop", text = "done" })
			t.equal(w.stores[project].request.digest.asks, { "work on " .. tag(project, w.ended[project]) })
			t.equal(others(w, project), before)
		end,
		tick = function(w, draw)
			local project, home = a_project(draw)
			run_in(w, project, home):job("suggest")
			for _, each in ipairs(PROJECTS) do
				t.equal(w.stores[each].request, nil)
				if w.waiting[each] then
					local newest = run_in(w, each, 1):project_data().composer
					t.contains(newest.placeholder, tag(each, w.waiting[each]), "the newest of " .. each)
					w.answered[each], w.waiting[each] = w.waiting[each], nil
				end
			end
		end,
		starts_with = function(w, draw)
			-- A run of one project starts with a prompt suggested in any.
			local from = draw(g.sampled_from(PROJECTS))
			local s = a_pending(w, from, draw)
			local project, home = a_project(draw)
			local before = others(w, project)
			run_in(w, project, home):start({ input = s.prompt })
			t.equal(others(w, project), before)
		end,
		dismisses = function(w, draw)
			-- With the id of a suggestion of any project: ids are a
			-- project's own, so another's may name one here or none.
			local from = draw(g.sampled_from(PROJECTS))
			local s = a_pending(w, from, draw)
			local project, home = a_project(draw)
			local before = others(w, project)
			local ok = pcall(function()
				run_in(w, project, home):action("dismiss", { id = s.id })
			end)
			if from == project then
				t.equal(ok, true)
			end
			t.equal(others(w, project), before)
		end,
		asks_again = function(w, draw)
			local project, home = a_project(draw)
			local before = others(w, project)
			local ok = pcall(function()
				run_in(w, project, home):action("again", {})
			end)
			t.equal(ok, w.answered[project] ~= nil)
			if ok then
				-- The request is the last answered run's again.
				w.waiting[project] = w.answered[project]
			end
			t.equal(others(w, project), before)
		end,
	},
	invariant = function(w)
		for _, project in ipairs(PROJECTS) do
			own_only(w, project)
		end
	end,
})

t.case("a run that ends in one project suggests nothing in another", function()
	local w = world()
	run_in(w, "alpha", 1, 1):run_end({ stop = "Stop", text = "done" })
	run_in(w, "beta", 2, 1):job("suggest")
	t.contains(run_in(w, "alpha", 1):project_data().composer.placeholder, "tag:alpha:1")
	t.equal(run_in(w, "alpha-2", 2):project_data(), {})
	t.equal(run_in(w, "beta", 3):project_data(), {})
	t.equal(w.stores["alpha-2"], {})
	t.equal(w.stores.beta, {})
end)

t.case("a project's suggestions are the same from each of its repositories", function()
	local w = world()
	run_in(w, "beta", 2, 1):run_end({ stop = "Stop", text = "done" })
	run_in(w, "beta", 1):job("suggest")
	local from_api = run_in(w, "beta", 1):project_data()
	t.equal(run_in(w, "beta", 3):project_data(), from_api)
	t.contains(from_api.composer.placeholder, "tag:beta:1")
end)

t.case("a prompt suggested in one project is not taken by a run of another", function()
	local w = world()
	run_in(w, "alpha", 1, 1):run_end({ stop = "Stop", text = "done" })
	run_in(w, "alpha", 1):job("suggest")
	local prompt = w.stores.alpha.suggestions[1].prompt
	run_in(w, "alpha-2", 1):start({ input = prompt })
	t.equal(w.stores.alpha.suggestions[1].status, "pending")
	t.equal(w.stores["alpha-2"], {})
	run_in(w, "alpha", 1):start({ input = prompt })
	t.equal(w.stores.alpha.suggestions[1].status, "taken")
end)

t.case("the page starts a run in its own project", function()
	local w = world()
	run_in(w, "beta", 1, 1):run_end({ stop = "Stop", text = "done" })
	run_in(w, "beta", 1):job("suggest")
	local start = t.ui.find(run_in(w, "beta", 2):page("suggested", {}), "button", function(node)
		return node.action == "heiko.start"
	end)[1]
	t.equal(start.args.project, "beta")
end)
