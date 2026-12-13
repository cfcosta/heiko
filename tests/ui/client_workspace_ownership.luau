-- Milestone gate (#409): Workspace modes (clean/combined diff, dirty/local changes,
-- conflicts, empty no-repos) owned by the Luau root without legacy-root-body.
-- Portable across both native and packaged roots (--screen-root-matrix native,packaged).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

local function assert_no_legacy_body_when_luau(app)
	local root = app:root()
	if root.kind == "luau" then
		t.equal(root.owner.package, "heiko-default-root", "packaged root owns workspace")
		t.equal(root.body_adapter, false, "workspace route must not use legacy-root-body")
	end
end

t.screen("client_workspace_ownership_modes_filter_move_extract_conflict_discard", function(app)
	for _, mode in ipairs({ "desktop", "phone" }) do
		app:reset()
		app[mode](app)
		local min_x = mode == "desktop" and 244 or nil

		-- 1. Clean / combined diff mode + update from main + launcher actions.
		app:open("workspace-clean")
		app:take_events()
		app:assert_route("Workspace")
		assert_no_legacy_body_when_luau(app)
		app:assert_layout_clean()

		app:click("Update from main")
		local update_events = app:take_events()
		t.equal(#update_events, 1, mode .. ": update emits one event")
		assert(update_events[1].UpdateProjectFromMain ~= nil, mode .. ": expected UpdateProjectFromMain")
		t.equal(update_events[1].UpdateProjectFromMain.project, "heiko-agent")

		if mode == "desktop" then
			assert(ui.find_button(app, "Open terminal", min_x) ~= nil, "desktop exposes Open terminal")
			assert(ui.find_button(app, "Open in editor", min_x) ~= nil, "desktop exposes Open in editor")
		else
			assert(ui.find_button(app, "Open terminal", nil) == nil, "phone omits Open terminal")
			assert(ui.find_button(app, "Open in editor", nil) == nil, "phone omits Open in editor")
		end
		assert_no_legacy_body_when_luau(app)

		-- 2. Dirty / local changes mode.
		app:open("workspace-dirty")
		app:take_events()
		app:assert_route("Workspace")
		assert_no_legacy_body_when_luau(app)
		app:assert_layout_clean()

		-- 3. Conflicts mode.
		app:open("workspace-conflict")
		app:take_events()
		app:assert_route("Workspace")
		assert_no_legacy_body_when_luau(app)
		app:assert_layout_clean()
	end

	-- 4. Empty no-repos mode -> Add repositories.
	app:reset()
	app:desktop()
	app:open("workspace-dirty")
	app:take_events()
	app:host_update({
		ProjectWorkspace = {
			project = "heiko-agent",
			revision = 500,
		},
	})
	app:assert_route("Workspace")
	t.equal(ui.has_text(app, "No repositories in this project yet.", 244), true, "empty destination shown")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	app:click("Add repositories")
	app:assert_route("Repositories")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()
end)
