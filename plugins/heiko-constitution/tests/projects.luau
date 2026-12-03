-- A constitution is a project's: its rules, what they flagged for
-- review and what they did are kept, checked and shown in that project
-- and in no other, whatever repository of the project a run works in.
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

-- A world of projects that share the host's stores, one database a
-- project; `rules` is the model: each project's rules, in order.
local function world()
	local w = { stores = {}, rules = {}, n = 0, asked = {} }
	for _, project in ipairs(PROJECTS) do
		w.stores[project] = {}
		w.rules[project] = {}
	end
	return w
end

-- The projects `text` names by a tag, `tag:project:n`, as a set.
local function tagged(text)
	local out = {}
	for project in string.gmatch(text, "tag:([%w%-]+):%d+") do
		out[project] = true
	end
	return out
end

-- Everything in `value` (JSON of it) was made in `project`.
local function only(value, project, what)
	for of in pairs(tagged(json.encode(value))) do
		t.equal(of, project, what)
	end
end

-- The run `id` of `project`, whose home is its repository number
-- `home`, with a decider that scores every question `score` and keeps
-- what it was asked in `w.asked`.
local function run_in(w, project, home, id, score)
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
		project_name = "The " .. project,
		run_repos = repos,
		project_repos = all,
		stores = w.stores,
		store = w.stores[project],
		decide = {
			ask = function(request)
				table.insert(w.asked, { project = project, request = request })
				local answers = {}
				for question in pairs(request.questions) do
					answers[question] = { probability = score or 0.1 }
				end
				return answers, 0
			end,
		},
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

-- A project's rules are the ones written in it, and what it keeps and
-- shows was made in it.
local function own_only(w, project)
	local kept = w.stores[project]
	local texts = {}
	for _, rule in ipairs((kept.constitution or {}).rules or {}) do
		table.insert(texts, rule.text)
	end
	t.equal(texts, w.rules[project], "the rules of " .. project)
	only(kept, project, "what " .. project .. " keeps")
	local r = run_in(w, project, 1)
	only(r:page("rules", {}), project, "the page of " .. project)
	local data = r:project_data()
	t.equal(data.rules, #w.rules[project])
	-- Its row in the sidebar says nothing: what waits is in the inbox.
	t.equal(data.nav, nil)
	local waiting = 0
	for key in pairs(kept) do
		if string.sub(key, 1, 7) == "review/" then
			waiting += 1
		end
	end
	t.equal(data.waiting, waiting, "what waits in " .. project)
	only(data.inbox, project, "the inbox of " .. project)
end

local function a_run(draw)
	local project = draw(g.sampled_from(PROJECTS))
	return project, draw(g.integers({ min = 1, max = #REPOS[project] })), draw(g.sampled_from(RUNS))
end

-- Writes a rule on shell commands in `project`, from the page.
local function write_rule(w, project, home)
	w.n += 1
	local text = "Never run tag:" .. project .. ":" .. w.n .. "."
	local r = run_in(w, project, home)
	r:action("open", {})
	r:action("write", { text = text })
	r:action("place", { place = "exec_command.cmd" })
	r:action("save", {})
	table.insert(w.rules[project], text)
	return text
end

-- A run of `project` calls a command and answers: the decider is asked
-- about that project's rules only.
local function check_run(w, project, home, id, score)
	w.n += 1
	w.asked = {}
	local r = run_in(w, project, home, id, score)
	r:start({ input = "work on tag:" .. project .. ":" .. w.n })
	r:before_tool({ id = "c" .. w.n, name = "exec_command", args = { cmd = "do tag:" .. project .. ":" .. w.n } })
	r:before_stop({ text = "Did tag:" .. project .. ":" .. w.n .. ".", turn = 1, reason = "stop" })
	t.equal(#w.asked, #w.rules[project] > 0 and 1 or 0, "asked once of the rules of " .. project)
	for _, asked in ipairs(w.asked) do
		only(asked.request, project, "what the decider is asked in " .. project)
		local questions = 0
		for _ in pairs(asked.request.questions) do
			questions += 1
		end
		t.equal(questions, #w.rules[project])
	end
	-- Its links to a rule open the page of its own project.
	t.ui.walk(r:view().inspector, function(node)
		if node.piece == "link" then
			t.equal(node.to.params.project, project)
		end
	end)
	for _, call in pairs(r:view().calls) do
		for _, part in ipairs({ call.badge, call.body }) do
			t.ui.walk(part, function(node)
				if node.piece == "link" then
					t.equal(node.to.params.project, project)
				end
			end)
		end
	end
	r:run_end({ stop = "Stop", text = "" })
	return r
end

t.machine("a project's rules check and show only its own runs", {
	init = world,
	steps = 30,
	rules = {
		writes_rule = {
			weight = 2,
			run = function(w, draw)
				local project, home = a_run(draw)
				local before = others(w, project)
				write_rule(w, project, home)
				t.equal(others(w, project), before)
			end,
		},
		runs = {
			weight = 3,
			run = function(w, draw)
				local project, home, id = a_run(draw)
				local before = others(w, project)
				-- Passed, flagged for review, or blocked.
				check_run(w, project, home, id, draw(g.sampled_from({ 0.1, 0.6, 0.95 })))
				t.equal(others(w, project), before)
			end,
		},
		looks_fine = function(w, draw)
			-- With what waits in any project: its key is that project's,
			-- so in another it names its own or nothing.
			local waiting = {}
			for _, project in ipairs(PROJECTS) do
				for key in pairs(w.stores[project]) do
					if string.sub(key, 1, 7) == "review/" then
						table.insert(waiting, key)
					end
				end
			end
			table.sort(waiting)
			t.assume(#waiting > 0)
			local key = draw(g.sampled_from(waiting))
			local project, home = a_run(draw)
			local before = others(w, project)
			run_in(w, project, home):action("fine", { id = key })
			t.equal(w.stores[project][key], nil)
			t.equal(others(w, project), before)
		end,
		settles = function(w, draw)
			local project, home = a_run(draw)
			t.assume(w.stores[project].constitution ~= nil)
			local before = others(w, project)
			run_in(w, project, home):action("settings", { value = draw(g.sampled_from({ "allow", "block" })) })
			run_in(w, project, home):action("settings", { max_holds = draw(g.integers({ min = 0, max = 3 })) })
			t.equal(others(w, project), before)
		end,
		removes_rules = function(w, draw)
			local project, home = a_run(draw)
			local before = others(w, project)
			local r = run_in(w, project, home)
			r:action("ask_reset", { yes = true })
			r:action("reset", {})
			w.rules[project] = {}
			t.equal(others(w, project), before)
		end,
	},
	invariant = function(w)
		for _, project in ipairs(PROJECTS) do
			own_only(w, project)
		end
	end,
}, { cases = 50 })

t.case("a rule written in one project checks no run of another", function()
	local w = world()
	write_rule(w, "alpha", 1)
	-- Blocked where the rule is, not asked about anywhere else.
	local held = run_in(w, "alpha", 1, "r1", 0.95)
	held:start({ input = "x" })
	t.equal(held:before_tool({ id = "c1", name = "exec_command", args = { cmd = "rm" } }) ~= nil, true)
	for _, other in ipairs({ "alpha-2", "beta" }) do
		w.asked = {}
		local r = run_in(w, other, 1, "r1", 0.95)
		t.equal(r:start({ input = "x" }), nil)
		t.equal(r:before_tool({ id = "c1", name = "exec_command", args = { cmd = "rm" } }), nil)
		t.equal(#w.asked, 0)
		t.equal(r:project_data().rules, 0)
		t.equal(w.stores[other].constitution, nil)
	end
end)

t.case("a project's rules are the same from each of its repositories", function()
	local w = world()
	local text = write_rule(w, "beta", 2)
	for home = 1, 3 do
		local r = run_in(w, "beta", home)
		t.equal(r:project_data().rules, 1)
		t.equal(tagged(json.encode(r:page("rules", {}))).beta, true, text)
		check_run(w, "beta", home, "r1", 0.1)
	end
end)

t.case("what one project's rules flag waits in that project only", function()
	local w = world()
	write_rule(w, "alpha", 1)
	write_rule(w, "alpha-2", 1)
	check_run(w, "alpha-2", 2, "r1", 0.6)
	t.equal(run_in(w, "alpha-2", 1):project_data().waiting, 1)
	t.equal(run_in(w, "alpha", 1):project_data().waiting, 0)
	t.equal(run_in(w, "beta", 1):project_data().waiting, 0)
	only(run_in(w, "alpha", 1):page("rules", {}), "alpha", "the page of alpha")
	-- A run of the same name in another project keeps its own counts.
	check_run(w, "alpha", 1, "r1", 0.1)
	t.equal(w.stores["alpha-2"]["run/r1"].stats.flagged, { "R1" })
	t.equal(w.stores.alpha["run/r1"].stats.flagged, {})
end)

t.case("removing one project's rules keeps another's", function()
	local w = world()
	write_rule(w, "alpha", 1)
	local kept = write_rule(w, "beta", 3)
	local r = run_in(w, "alpha", 1)
	r:action("ask_reset", { yes = true })
	r:action("reset", {})
	t.equal(#w.stores.alpha.constitution.rules, 0)
	t.equal(w.stores.beta.constitution.rules[1].text, kept)
end)

t.case("rules that cannot be read are said by the project's name", function()
	local w = world()
	w.stores.beta.constitution =
		{ on_error = "allow", max_holds = 3, rules = { { id = "R1", text = "x", on = { "final answer" }, review = 0.9, block = 0.2 } } }
	local r = run_in(w, "beta", 2)
	t.equal(r:start({ input = "x" }), heiko.fail("The constitution stored for The beta is not valid: Rule R1: review (0.9) is above block (0.2)"))
	t.equal(t.ui.has_text(r:page("rules", {}), "The rules for The beta can't be read, so runs in The beta fail at start"), true)
	-- The other projects' runs start.
	t.equal(run_in(w, "alpha", 1):start({ input = "x" }), nil)
end)
