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

t.screen("selecting a repository during onboarding preserves the typed project name", function(app)
	app:desktop()
	app:open("new-project")
	app:assert_visible("input-project-name")

	app:click("input-project-name")
	app:type("my-app")
	app:assert_text("my-app")

	-- Toggling a repository must not reset the project name field.
	app:click("setup-repo-0")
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

t.screen("model selection on New run opens picker and changes default model", function(app)
	app:desktop()
	app:open("new-run")
	app:assert_visible("composer-model-picker")

	app:click("composer-model-picker")
	app:assert_visible("model-picker-popover")

	-- Pick a model option from the popover.
	local picked = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 11) == "pick-model-" then
			picked = el
		end
	end
	t.equal(picked ~= nil, true, "model picker lists selectable models")

	app:take_events()
	app:click(picked.id)
	local events = app:take_events()
	local updated = false
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.SetDefaultModel ~= nil then
			t.equal(ev.SetDefaultModel.choice.model, picked.text, "SetDefaultModel uses the picked model")
			updated = true
		end
	end
	t.equal(updated, true, "picking a model emits SetDefaultModel")
	app:assert_text(picked.text)
end)

t.screen("selecting runs on the sidebar navigates between runs", function(app)
	app:desktop()
	app:open("inbox")

	local nav_runs = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 8) == "nav-run-" then
			table.insert(nav_runs, el)
		end
	end
	t.equal(#nav_runs >= 2, true, "sidebar lists at least two runs")

	local first_id = string.sub(nav_runs[1].id, 9)
	app:click(nav_runs[1].id)
	t.equal(app:route(), 'Run(RunId("' .. first_id .. '"))', "clicking first sidebar run navigates to it")
	app:assert_layout_clean()

	local second_id = string.sub(nav_runs[2].id, 9)
	app:click(nav_runs[2].id)
	t.equal(app:route(), 'Run(RunId("' .. second_id .. '"))', "clicking second sidebar run switches to it")
	app:assert_layout_clean()
end)

t.screen("github onboarding copy code button works cleanly", function(app)
	app:desktop()
	app:open("github")
	app:assert_visible("Copy code and open GitHub again")
	app:click("Copy code and open GitHub again")
	app:assert_layout_clean()
end)
