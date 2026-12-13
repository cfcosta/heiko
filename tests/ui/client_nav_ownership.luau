-- Milestone gate (#404): Luau root owns all navigation and discovery screens across desktop and phone.
-- Portable across both native and packaged roots (--screen-root-matrix native,packaged).
local heiko = require("heiko")
local t = heiko.test

local function assert_no_legacy_body_when_luau(app)
	local root = app:root()
	if root.kind == "luau" then
		t.equal(root.owner.package, "heiko-default-root", "packaged root owns navigation")
		t.equal(root.body_adapter, false, "navigation/discovery route must not use legacy-root-body")
	end
end

t.screen("client_nav_ownership_active_project_search_resize_more", function(app)
	app:desktop()
	app:open("active")
	app:seed_catalog({
		projects = {
			{ id = "proj-a", name = "Alpha" },
			{ id = "proj-b", name = "Beta" },
		},
	})
	app:host_update({ History = json.decode("[]") })
	app:seed_run({
		id = "hist-run-a",
		title = "Alpha active run",
		project = "proj-a",
		repo = "alpha-repo",
		status = "running",
	})
	app:seed_run({
		id = "hist-run-b",
		title = "Beta historical run",
		project = "proj-b",
		repo = "beta-repo",
		status = "done",
		inbox_status = "done",
	})
	app:take_events()

	-- 1. Active screen on desktop.
	t.equal(app:route(), "Active", "starts on Active")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	-- 2. Switch project to proj-b via sidebar project switcher.
	app:click("Beta")
	t.equal(app:workspace_selection().project, "proj-b", "project switches to proj-b")
	local events = app:take_events()
	local saw_open_projects = false
	for _, event in ipairs(events) do
		if event.OpenProjects ~= nil then
			saw_open_projects = true
		end
	end
	t.equal(saw_open_projects, true, "project switch emits OpenProjects")
	assert_no_legacy_body_when_luau(app)

	-- 3. Open Search via Ctrl+K, search for historical run in proj-b, and open it.
	app:key("ctrl+k")
	app:assert_visible("search-palette-dialog")
	app:type("Beta historical run")
	app:key("enter")
	t.equal(app:route(), 'Run(RunId("hist-run-b"))', "Search opens exact historical run")
	t.equal(app:workspace_selection().project, "proj-b", "project stays proj-b after Search")
	assert_no_legacy_body_when_luau(app)

	-- 4. Resize to phone and return via More drawer to History, then Active work.
	app:resize(390, 844)
	app:take_events()
	app:click("More")
	app:click("History")
	t.equal(app:route(), "History", "More drawer navigates to History on phone")
	t.equal(app:workspace_selection().project, "proj-b", "project stays proj-b on phone History")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	app:click("More")
	app:click("Active work")
	t.equal(app:route(), "Active", "More drawer returns to Active work on phone")
	t.equal(app:workspace_selection().project, "proj-b", "project stays proj-b after returning via More")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()
	t.equal(#app:take_events(), 0, "phone More navigation emits zero unexpected workspace events")
end)
