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
	app:open("new-project")
	app:assert_visible("Clone 2 repositories")
	app:take_events()
	app:click("Clone 2 repositories")
	t.equal(#app:take_events(), 0, "clicking disabled Clone 2 repositories emits nothing")
	t.equal(app:route(), "Setup(Repos)", "stays on Setup(Repos) until named")
end)

t.screen("onboarding repo filter narrows visible repositories without losing project name", function(app)
	app:desktop()
	app:open("new-project")
	app:assert_visible("input-project-name")
	app:assert_visible("input-repo-filter")

	app:click("input-project-name")
	app:type("heiko-core")
	app:assert_text("heiko-core")

	app:click("input-repo-filter")
	app:type("docbert")
	app:assert_text("docbert")
	app:assert_text("heiko-core")
	app:assert_layout_clean()
end)

t.screen("onboarding advances from welcome through model and github skip to repos", function(app)
	app:desktop()
	app:open("welcome")
	app:click("Get started")
	local after_welcome = app:route()
	t.equal(after_welcome ~= "Setup(Welcome)", true, "Get started advances past Welcome")

	-- Model step is required (no skip), and shows ChatGPT sign-in.
	app:open("model")
	app:assert_text("ChatGPT")
	app:assert_layout_clean()

	-- GitHub step is optional: clicking Skip for now advances to Setup(Repos).
	app:open("github")
	app:assert_visible("Skip for now")
	app:click("Skip for now")
	local after_github = app:route()
	t.equal(
		after_github ~= 'Setup(Plugin { plugin: "heiko-luau-plugins", step: "heiko-github/sign-in" })',
		true,
		"Skip for now leaves GitHub step, got: " .. after_github
	)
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
	app:assert_visible("Skip for now")

	app:open("ready")
	app:assert_layout_clean()
end)

t.screen("selecting a repository during onboarding preserves the typed project name", function(app)
	app:desktop()
	app:open("new-project")
	app:assert_visible("input-project-name")

	app:click("input-project-name")
	app:type("my-app")
	app:assert_text("my-app")

	-- Toggling a repository must not reset the project name field.
	app:click("cfcosta/heiko-agent")
	app:assert_text("my-app")

	-- With a project name and selected repositories, clicking Clone emits CloneRepos into that project.
	app:take_events()
	app:click("clone")
	local events = app:take_events()
	local cloned = false
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.CloneRepos ~= nil then
			t.equal(ev.CloneRepos.into, { New = "my-app" }, "clones into the typed project name")
			cloned = true
		end
	end
	t.equal(cloned, true, "clicking clone emits CloneRepos")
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
