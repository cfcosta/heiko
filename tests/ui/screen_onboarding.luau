-- Onboarding, model and GitHub setup, and repository selection and recovery.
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

	app:click("Cancel")
	local route = app:route()
	t.equal(route ~= "Setup(Repos)", true, "Cancel leaves the Repos step")
end)

t.screen("a filtered repository list keeps the hidden selection", function(app)
	app:desktop()
	app:open("repos")
	app:take_events()
	app:click("input-repo-filter")
	app:type("docbert")
	app:assert_visible("cfcosta/docbert")
	require("ui").assert_not_hittable(app, "cfcosta/heiko-agent")
	app:assert_layout_clean()
	require("ui").click(app, "Clone 2 repositories")
	require("checkout").requests(app, {"cfcosta/heiko-agent", "cfcosta/docbert"})
	app:assert_route("Setup(Cloning)")
end)

t.screen("first launch connects a model and GitHub remains optional", function(app)
	app:desktop()
	app:open("welcome")
	app:click("Get started")
	local after_welcome = app:route()
	t.equal(after_welcome ~= "Setup(Welcome)", true, "Get started advances past Welcome")

	-- Model step is required (no skip), and shows ChatGPT sign-in.
	app:open("model")
	app:assert_text("ChatGPT")
	app:assert_layout_clean()

	-- Skipping GitHub advances cleanly to Inbox without showing Cancel.
	app:open("github")
	app:assert_visible("Skip for now")
	require("ui").assert_not_hittable(app, "Cancel")
	app:click("Skip for now")
	app:assert_route("Issues { view: Board, column: None, filters: {} }")
	app:assert_layout_clean()

	-- Already signed in to GitHub lets the user continue cleanly without opening Repos.
	app:open("github-signed-in")
	app:take_events()
	app:assert_text("Signed in to GitHub")
	app:assert_visible("Continue")
	app:click("Continue")
	app:assert_route("Issues { view: Board, column: None, filters: {} }")
	for _, ev in ipairs(app:take_events()) do
		t.equal(ev ~= "RefreshRepos", true, "onboarding Continue must not request RefreshRepos")
	end
	app:assert_layout_clean()
end)

t.screen("onboarding welcome advances to model setup and renders plugin steps", function(app)
	app:desktop()
	app:open("welcome")
	app:assert_layout_clean()
	app:assert_visible("Get started")

	app:take_events()
	app:click("Get started")
	local route = app:route()
	t.equal(route ~= "Setup(Welcome)", true, "clicking Get started leaves Setup(Welcome), got: " .. route)

	app:open("model")
	app:assert_layout_clean()
	app:assert_text("ChatGPT")

	app:open("github")
	app:assert_layout_clean()
	app:assert_text("GitHub")

	app:open("repos")
	app:assert_layout_clean()
	app:assert_visible("Cancel")

	app:open("ready")
	app:assert_layout_clean()
end)

t.screen("GitHub onboarding Copy code copies the device code", function(app)
	app:desktop()
	app:open("github")
	app:assert_visible("Copy code and open GitHub again")
	app:click("Copy code and open GitHub again")
	app:assert_layout_clean()
end)

t.screen("chatgpt onboarding states render cleanly and sign-in emits PluginAct", function(app)
	app:desktop()

	-- Signed out state has "Continue with ChatGPT →" button that emits PluginAct.
	app:open("model")
	app:assert_text("ChatGPT")
	app:assert_visible("Continue with ChatGPT →")
	app:assert_layout_clean()
	app:take_events()
	app:click("Continue with ChatGPT →")
	local events = app:take_events()
	local saw_chatgpt_act = false
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.PluginAct ~= nil and ev.PluginAct.plugin == "heiko-chatgpt" then
			saw_chatgpt_act = true
		end
	end
	t.equal(saw_chatgpt_act, true, "clicking Continue with ChatGPT emits heiko-chatgpt PluginAct")

	-- Other ChatGPT plan states render without layout issues.
	for _, name in ipairs({ "plan-signing-in", "model-signed-in", "plan-declined", "not-eligible" }) do
		app:open(name)
		app:assert_layout_clean()
	end

	-- GitHub onboarding states also render cleanly.
	for _, name in ipairs({ "github", "token", "github-signed-in" }) do
		app:open(name)
		app:assert_layout_clean()
	end
end)

t.screen("GitHub onboarding Copy code also opens the verification URL", function(app)
	app:desktop()
	app:open("github")
	app:take_clipboard()
	app:take_open_urls()

	app:assert_visible("Copy code and open GitHub again")
	app:click("Copy code and open GitHub again")

	local copied = app:take_clipboard()
	local urls = app:take_open_urls()
	t.equal(#copied, 1, "clicking Copy code queues the device code on the clipboard")
	t.equal(#copied[1] >= 4, true, "copied device code is non-empty")
	t.equal(#urls, 1, "clicking Copy code also opens GitHub verification URL")
	t.equal(string.sub(urls[1], 1, 8), "https://", "opened URL is https")
end)
