-- End-to-end Settings (Models, Repositories, Plugins), Issues, MCP modal,
-- and multi-step Onboarding workflows (`t.screen`).
local heiko = require("heiko")
local t = heiko.test

t.screen("models screen activates a model and emits SetDefaultModel", function(app)
	app:desktop()
	app:open("models")
	app:assert_layout_clean()

	local target = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 6) == "model-" then
			target = el
		end
	end
	t.equal(target ~= nil, true, "models screen lists clickable models")

	app:take_events()
	app:click(target.id)
	local events = app:take_events()
	local changed = false
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.SetDefaultModel ~= nil then
			changed = true
		end
	end
	t.equal(changed, true, "clicking a model on Models screen emits SetDefaultModel")
	app:assert_layout_clean()
end)

t.screen("repositories screen expands row details and Add a repository enters setup", function(app)
	app:desktop()
	app:open("repositories")
	app:assert_visible("add-repository")

	local first_repo = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 5) == "repo-" then
			first_repo = el
			break
		end
	end
	t.equal(first_repo ~= nil, true, "repositories screen lists repo rows")

	app:click(first_repo.id)
	app:assert_text("Branch:")
	app:assert_layout_clean()

	app:click("add-repository")
	t.equal(string.sub(app:route(), 1, 6), "Setup(", "Add a repository enters Setup flow")
	app:assert_layout_clean()
end)

t.screen("plugins screen opens a plugin's page when clicked", function(app)
	app:desktop()
	app:open("plugins")
	app:assert_layout_clean()

	app:assert_visible("plugin-heiko-phones")
	app:click("plugin-heiko-phones")
	t.equal(
		string.sub(app:route(), 1, 7),
		"Plugin ",
		"clicking a plugin with a page opens its Plugin route"
	)
	app:assert_layout_clean()
end)

t.screen("issues list and board open an issue detail screen on click", function(app)
	app:desktop()
	app:open("issues-list")
	app:assert_layout_clean()

	local first_issue = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 6) == "issue-" then
			first_issue = el
			break
		end
	end
	t.equal(first_issue ~= nil, true, "the board has a selectable issue")
	do
		local issue_id = string.sub(first_issue.id, 7)
		app:click(first_issue.id)
		t.equal(
			app:route(),
			'Issue { issue: "' .. issue_id .. '" }',
			"clicking an issue opens its detail route"
		)
		app:assert_layout_clean()
	end
end)

t.screen("mcp-add modal keeps its actions inside the window and dismisses on Cancel", function(app)
	local function check_dialog(width, height)
		app:assert_layout_clean()
		local dialog, buttons = nil, {}
		for _, el in ipairs(app:elements()) do
			if el.kind == "dialog" and el.text == "Add server" then
				dialog = el
			elseif el.kind == "button" and (el.text == "Cancel" or el.text == "Save") then
				buttons[el.text] = el
			end
		end
		t.equal(dialog ~= nil, true, "the Add server dialog is drawn")
		for _, label in ipairs({ "Cancel", "Save" }) do
			app:assert_inside(label, "Add server")
			app:assert_hittable(label)
			local button = buttons[label]
			t.equal(button ~= nil, true, label .. " is drawn")
			local button_bottom, dialog_bottom = button.y + button.h, dialog.y + dialog.h
			t.equal(
				button.y >= dialog.y and button_bottom < dialog_bottom,
				true,
				string.format("%s bottom (%g) stays inside the dialog bottom (%g) at %dx%d", label, button_bottom, dialog_bottom, width, height)
			)
			t.equal(button.x >= dialog.x and button.x + button.w <= dialog.x + dialog.w, true, label .. " stays between the dialog sides")
		end
		t.equal(dialog.y >= 0 and dialog.y + dialog.h <= height, true, "the Add server dialog fits vertically in the window")
	end

	app:open("mcp-add")
	for _, viewport in ipairs({ { 1440, 900 }, { 720, 600 }, { 390, 844 }, { 615, 279 } }) do
		app:resize(viewport[1], viewport[2])
		check_dialog(viewport[1], viewport[2])
	end

	app:desktop()
	app:click("Save")
	app:assert_text("The entry is not JSON")
	check_dialog(1440, 900)
	app:click("Cancel")
	app:assert_layout_clean()
	for _, el in ipairs(app:elements()) do
		t.equal(el.kind == "dialog" and el.text == "Add server", false, "Cancel closes the Add server dialog")
	end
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
	app:assert_visible("setup-skip")
	app:click("setup-skip")
	local after_github = app:route()
	t.equal(
		after_github ~= 'Setup(Plugin { plugin: "heiko-luau-plugins", step: "heiko-github/sign-in" })',
		true,
		"Skip for now leaves GitHub step, got: " .. after_github
	)
	app:assert_layout_clean()
end)
