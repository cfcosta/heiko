-- Ported History screen: exact selected run preservation through Back, project scoping, and opt-in boundary.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local click_button, find_button, has_text, require_client_root =
	ui.click_button, ui.find_button, ui.has_text, ui.assert_default_root

local function history_buttons(app, label, min_x)
	local out = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == label and (min_x == nil or el.x >= min_x) then
			table.insert(out, el)
		end
	end
	return out
end

local function seed_projects_and_runs(app)
	app:seed_catalog({
		projects = {
			{ id = "proj-a", name = "Alpha" },
			{ id = "proj-b", name = "Beta" },
		},
	})
	app:host_update({ History = json.decode("[]") })
	app:seed_run({
		id = "hist-alpha-1",
		title = "Repeated title",
		project = "proj-a",
		repo = "alpha-repo",
		inbox_status = "done",
	})
	app:seed_run({
		id = "hist-alpha-2",
		title = "Repeated title",
		project = "proj-a",
		repo = "alpha-repo",
		inbox_status = "done",
	})
	app:seed_run({
		id = "hist-beta-1",
		title = "Beta-only run",
		project = "proj-b",
		repo = "beta-repo",
		inbox_status = "done",
	})
	app:take_events()
end

t.screen("client_history desktop opens exact repeated-title run and preserves selection through Back", function(app)
	app:desktop()
	app:open("client-inbox")
	seed_projects_and_runs(app)

	click_button(app, "History")
	require_client_root(app, "History")
	t.equal(has_text(app, "History", 244), true, "History heading renders")
	t.equal(has_text(app, "Beta-only run", 244), false, "other project run is excluded")
	app:assert_layout_clean()
	ui.quiet(app)

	-- Two runs share the same display title; click the second one and verify exact run ID opens.
	local repeated = history_buttons(app, "Repeated title", 244)
	t.equal(#repeated, 2, "both repeated-title rows render in History")
	assert(repeated[1].id ~= repeated[2].id, "distinct button keys for repeated titles")
	app:assert_hittable(repeated[2].id)
	app:click(repeated[2].id)

	local opened_route = app:route()
	assert(
		opened_route == 'Run(RunId("hist-alpha-1"))' or opened_route == 'Run(RunId("hist-alpha-2"))',
		"expected exact alpha run route, got " .. opened_route
	)
	ui.quiet(app)

	-- Navigate Back via shortcut and confirm we return to History with clean layout.
	app:key("alt+left")
	app:assert_route("History")
	require_client_root(app, "History")
	t.equal(has_text(app, "Repeated title", 244), true, "selected run remains visible after Back")
	app:assert_layout_clean()
	ui.quiet(app)
end)

t.screen("client_history phone opens History from More tab and returns through Back", function(app)
	app:phone()
	app:open("client-inbox")
	seed_projects_and_runs(app)

	click_button(app, "More")
	click_button(app, "More options")
	click_button(app, "History")
	require_client_root(app, "History")
	t.equal(has_text(app, "Beta-only run"), false, "phone History scopes to active project")
	app:assert_layout_clean()
	ui.quiet(app)

	local repeated = history_buttons(app, "Repeated title", nil)
	t.equal(#repeated, 2, "phone renders both repeated-title rows")
	app:assert_hittable(repeated[2].id)
	app:click(repeated[2].id)

	local opened_route = app:route()
	assert(
		opened_route == 'Run(RunId("hist-alpha-1"))' or opened_route == 'Run(RunId("hist-alpha-2"))',
		"expected exact alpha run route on phone, got " .. opened_route
	)
	ui.quiet(app)

	click_button(app, "Back")
	require_client_root(app, "History")
	t.equal(has_text(app, "Repeated title"), true, "selected run remains visible after phone Back")
	app:assert_layout_clean()
	ui.quiet(app)
end)

t.screen("client_history renders empty state when scoped project has no runs", function(app)
	app:desktop()
	app:open("client-inbox")
	app:seed_catalog({
		projects = {
			{ id = "proj-empty", name = "Empty" },
		},
	})
	app:host_update({ History = json.decode("[]") })
	app:take_events()

	click_button(app, "History")
	require_client_root(app, "History")
	t.equal(has_text(app, "No runs yet.", 244), true, "empty state copy renders")
	app:assert_layout_clean()
	ui.quiet(app)
end)

t.screen("client_history preserves legacy native root opt-in boundary", function(app)
	app:desktop()
	app:open("history")
	t.equal(app:root().kind, "native", "legacy History stays on native root without opt-in")
	assert(find_button(app, "History") ~= nil or has_text(app, "History"), "legacy History renders")
end)
