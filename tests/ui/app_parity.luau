-- End-to-end app and visual parity tests across every core Heiko workflow
-- (onboarding, models, repositories, plugins, inbox, runs, ask, land, PR,
-- compare, plan, history, issues, and phone pairing).
--
-- Verified against GPUI first (green), then driven against Rune (red -> green).
local heiko = require("heiko")
local t = heiko.test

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

t.screen("models screen shows providers and model choices cleanly", function(app)
	app:desktop()
	app:open("models")
	app:assert_layout_clean()
	app:assert_text("Models")
	app:assert_text("gpt-")
end)

t.screen("repositories screen lists repos and opens row actions", function(app)
	app:desktop()
	app:open("repositories")
	app:assert_layout_clean()
	app:assert_visible("Add a repository")

	app:open("repository-open")
	app:assert_layout_clean()
	app:assert_visible("Add a repository")
end)

t.screen("plugins screen lists plugins and opens plugin pages", function(app)
	app:desktop()
	app:open("plugins")
	app:assert_layout_clean()
	app:assert_text("Plugins")

	app:open("memory")
	app:assert_layout_clean()
	app:assert_text("Memory")

	app:open("constitution")
	app:assert_layout_clean()
	app:assert_text("Constitution")
end)

t.screen("inbox, run, ask, land, compare, plan, pr, and history render cleanly", function(app)
	app:desktop()
	for _, screen in ipairs({
		"inbox",
		"inbox-ask",
		"inbox-land",
		"run",
		"ask",
		"land",
		"compare",
		"plan",
		"pr",
		"pr-opened",
		"history",
	}) do
		app:open(screen)
		app:assert_layout_clean()
	end
end)

t.screen("issues board, list, and detail render cleanly", function(app)
	app:desktop()
	for _, screen in ipairs({ "issues-board", "issues-list", "issue" }) do
		app:open(screen)
		app:assert_layout_clean()
	end
end)

t.screen("pairing and phones screens render cleanly on desktop and phone", function(app)
	app:desktop()
	app:open("phones")
	app:assert_layout_clean()

	app:phone()
	for _, screen in ipairs({ "pair", "pair-scan", "pair-address", "pair-paired" }) do
		app:open(screen)
		app:assert_layout_clean()
	end
end)
