-- Interactive tests for the Repositories and Plugins screens (`t.screen`).
local heiko = require("heiko")
local t = heiko.test

local function find_element(app, id)
	for _, el in ipairs(app:elements()) do
		if el.id == id then
			return el
		end
	end
	return nil
end

t.screen("repositories screen expands a row and emits UpdateRepo, MoveRepo, and RemoveRepo", function(app)
	app:desktop()
	app:open("repositories")
	app:assert_visible("add-repository")
	app:assert_layout_clean()

	local first_repo = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 5) == "repo-" then
			first_repo = el
			break
		end
	end
	t.equal(first_repo ~= nil, true, "repositories screen lists repo rows")

	local repo_name = string.sub(first_repo.id, 6)
	local update_id = "repo-update-" .. repo_name
	local remove_id = "repo-remove-" .. repo_name
	local move_prefix = "repo-move-" .. repo_name .. "-"

	app:click(first_repo.id)
	app:assert_text("Branch:")
	app:assert_visible(update_id)
	app:assert_visible(remove_id)
	app:assert_layout_clean()

	-- Click Update and assert WorkspaceEvent::UpdateRepo is emitted.
	app:take_events()
	app:click(update_id)
	local update_events = app:take_events()
	local saw_update = false
	for _, ev in ipairs(update_events) do
		if type(ev) == "table" and ev.UpdateRepo ~= nil and ev.UpdateRepo.repo == repo_name then
			saw_update = true
		end
	end
	t.equal(saw_update, true, "clicking Update emits UpdateRepo for " .. repo_name)

	-- The demo has multiple projects. Require and exercise the Move button.
	local move_btn = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, #move_prefix) == move_prefix then
			move_btn = el
			break
		end
	end
	t.equal(move_btn ~= nil, true, "a repository can move to another project")
	do
		app:take_events()
		app:click(move_btn.id)
		local move_events = app:take_events()
		local saw_move = false
		for _, ev in ipairs(move_events) do
			if type(ev) == "table" and ev.MoveRepo ~= nil and ev.MoveRepo.repo == repo_name then
				saw_move = true
			end
		end
		t.equal(saw_move, true, "clicking Move emits MoveRepo for " .. repo_name)
	end

	-- Click Remove and assert WorkspaceEvent::RemoveRepo is emitted.
	app:take_events()
	app:click(remove_id)
	local remove_events = app:take_events()
	local saw_remove = false
	for _, ev in ipairs(remove_events) do
		if type(ev) == "table" and ev.RemoveRepo ~= nil and ev.RemoveRepo.repo == repo_name then
			saw_remove = true
		end
	end
	t.equal(saw_remove, true, "clicking Remove emits RemoveRepo for " .. repo_name)

	-- Verify expanded repo row stays clean on narrow (720px) and phone (390px) widths.
	app:resize(720, 900)
	app:assert_layout_clean()

	app:phone()
	app:assert_layout_clean()
end)

t.screen("plugins screen toggles a plugin without navigating away and opens plugin page on left click", function(app)
	app:desktop()
	app:open("plugins")
	app:assert_route("Plugins")
	app:assert_visible("plugin-heiko-phones")
	app:assert_visible("plugin-toggle-heiko-phones")
	app:assert_layout_clean()

	local before = find_element(app, "plugin-toggle-heiko-phones")
	t.equal(before ~= nil, true, "plugin toggle pill is present")
	t.equal(before.text, "on", "plugin starts enabled")

	-- Clicking the toggle pill flips state without leaving Plugins.
	app:click("plugin-toggle-heiko-phones")
	app:assert_route("Plugins")
	local after_off = find_element(app, "plugin-toggle-heiko-phones")
	t.equal(after_off ~= nil, true, "plugin toggle pill stays visible after toggling off")
	t.equal(after_off.text, "off", "clicking toggle flips plugin to off")
	app:assert_layout_clean()

	-- Clicking again restores enabled state without leaving Plugins.
	app:click("plugin-toggle-heiko-phones")
	app:assert_route("Plugins")
	local after_on = find_element(app, "plugin-toggle-heiko-phones")
	t.equal(after_on ~= nil, true, "plugin toggle pill stays visible after toggling on")
	t.equal(after_on.text, "on", "clicking toggle again flips plugin back to on")

	-- Verify zero horizontal overflow on narrow (720px) and phone (390px) widths.
	app:resize(720, 900)
	app:assert_layout_clean()

	app:phone()
	app:assert_layout_clean()

	-- Clicking the left plugin area still opens the plugin's page.
	app:desktop()
	app:click("plugin-heiko-phones")
	t.equal(
		string.sub(app:route(), 1, 7),
		"Plugin ",
		"clicking plugin-heiko-phones opens its Plugin route"
	)
	app:assert_layout_clean()
end)
