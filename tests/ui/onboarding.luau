-- Onboarding user journeys driven through headless GPUI (`t.screen`).
local heiko = require("heiko")
local t = heiko.test

t.screen("failed repo fetch can retry and skip", function(app)
	app:open("repos")
	-- Simulate a first-run failure where no repos have loaded yet.
	app:host_update({ Setup = { Repos = array({}) } })
	app:host_update({ Setup = { ReposFailed = "offline" } })
	app:assert_text("Could not load repositories: offline")

	app:take_events()
	app:click("Try again")
	local events = app:take_events()
	t.equal(events[1], "RefreshRepos", "clicking Try again emits RefreshRepos")

	app:click("Skip for now")
	-- After Repos, onboarding advances to the Memories step (or Ready/NewRun).
	local route = app:route()
	t.equal(route ~= "Setup(Repos)", true, "Skip for now leaves the Repos step")
end)

t.screen("failed clone on Ready can retry or skip to app", function(app)
	app:open("ready")
	app:host_update({
		Setup = {
			Clone = {
				name = "cfcosta/heiko-agent",
				state = { Failed = "network timeout" },
				id = json.null,
			},
		},
	})
	app:assert_visible("Retry clone")

	app:take_events()
	app:click("Retry clone")
	local events = app:take_events()
	t.equal(
		events[1],
		{ CloneRepos = { repos = { "cfcosta/heiko-agent" }, into = { New = "heiko" } } },
		"clicking Retry clone re-emits CloneRepos into the named project"
	)

	app:click("Skip to app")
	-- The app opens on the inbox, on its Waiting tab with no item open.
	t.equal(app:route(), "Inbox { done: false, item: None }", "Skip to app exits onboarding to the inbox")
end)

t.screen("new project requires a name before cloning", function(app)
	app:resize(1440, 1900)
	app:open("new-project")
	app:assert_visible("Name your project")
	app:take_events()
	app:click("Name your project")
	t.equal(#app:take_events(), 0, "clicking disabled Name your project emits nothing")
	t.equal(app:route(), "Setup(Repos)", "stays on Setup(Repos) until named")
end)
