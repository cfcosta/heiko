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
		-- First-run setup makes a project of its own of each repository.
		{ CloneRepos = { repos = { "cfcosta/heiko-agent" }, into = "Own" } },
		"clicking Retry clone re-emits CloneRepos"
	)

	app:click("Skip to app")
	-- The app opens on the inbox, on its Waiting tab with no item open.
	t.equal(app:route(), "Inbox { done: false, item: None }", "Skip to app exits onboarding to the inbox")
end)
