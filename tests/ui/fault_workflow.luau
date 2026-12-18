-- Failure delivery is scoped to the run. Only a matching answer unlocks retry.
local t = require("heiko").test
local ui = require("ui")
local g = t.gen
local stages = {
	{ "ship-review", "Write", "PreparePullRequest", "Write again" },
	{ "ship-draft", "Open pull request", "CreatePullRequest", "Retry open" },
	{ "ship-ready", "Merge", "MergePullRequest", "Retry merge" },
}

-- The id of the stage's action button. The label alone is not enough:
-- the step header also shows the word "Merge".
local function button(m)
	local label = m.failure ~= nil and m.stage[4] or m.stage[2]
	return assert(ui.find_button(m.app, label), "missing button " .. label).id
end

local function submit(m)
	local app = m.app
	local target = button(m)
	app:assert_hittable(target)
	app:click(target)
	local events = app:take_events()
	t.equal(#events, 1)
	t.equal(events[1][m.stage[3]].run, "retry-after")
	if m.original then t.equal(events, m.original) end
	m.original = events
	m.failure = nil
end

local function start(app, phone, stage)
	if phone then app:phone() else app:desktop() end
	app:open(stage[1])
	app:take_events()
	local m = { app = app, stage = stage, phone = phone, attempts = 0 }
	submit(m)
	return m
end

local function check(m)
	local app = m.app
	app:assert_route('PullRequest(RunId("retry-after"))')
	app:assert_layout_clean()
	t.equal(#app:take_events(), 0)
	if m.failure then
		app:assert_text(m.failure)
		app:assert_hittable(button(m))
	else
		ui.assert_not_text(app, "refused")
		ui.assert_not_text(app, "unrelated")
	end
end

local rules = {
	peer = function(m)
		m.app:host_update({ ShipFailed = { run = "backoff", error = "unrelated" } })
	end,
	resize = function(m)
		m.phone = not m.phone
		if m.phone then m.app:phone() else m.app:desktop() end
	end,
	reject = function(m)
		t.assume(m.failure == nil)
		m.attempts += 1
		m.failure = "refused " .. m.attempts
		m.app:host_update({ ShipFailed = { run = "retry-after", error = m.failure } })
	end,
	retry = function(m)
		t.assume(m.failure ~= nil)
		submit(m)
	end,
}

for _, mode in ipairs({ "desktop", "phone" }) do
	for _, stage in ipairs(stages) do
		t.screen(stage[1] .. " workflow rejects and retries on " .. mode, function(app)
			local m = start(app, mode == "phone", stage)
			check(m)
			for _, action in ipairs({ "peer", "reject", "peer", "retry", "resize", "reject", "retry" }) do
				rules[action](m)
				check(m)
			end
		end)
	end

	t.screen("repository workflow recovers after repeated fetch failures on " .. mode, function(app)
		app[mode](app)
		app:open("repos")
		app:host_update({ Setup = { Repos = array({}) } })
		app:take_events()
		for _, reason in ipairs({ "offline", "timeout" }) do
			app:host_update({ Setup = { ReposFailed = reason } })
			app:assert_route("Setup(Repos)")
			app:assert_text("Could not load repositories: " .. reason)
			app:assert_hittable("Try again")
			t.equal(#app:take_events(), 0)
			app:click("Try again")
			t.equal(app:take_events(), { "RefreshRepos" })
		end
		local repo = { name = "acme/api", description = "API", branch = "main", selected = false }
		app:host_update({ Setup = { Repos = { repo } } })
		app:assert_text(repo.name)
		app:assert_hittable("acme/api")
		app:assert_layout_clean()
		t.equal(#app:take_events(), 0)
	end)
end

t.screen_machine("shipping workflow keeps failures local across viewport changes", {
	init = function(draw, app)
		return start(app, draw(g.booleans()), draw(g.sampled_from(stages)))
	end,
	steps = 12,
	rules = rules,
	invariant = check,
}, { cases = 12 })
