-- Ported Workspace header, run rail, banners, empty state, and native launch controls.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.has_text, ui.assert_default_root

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_workspace_rail " .. mode .. " renders runs, excludes run, updates from main, and keeps surface separate",
		function(app)
			app[mode](app)
			app:open("client-inbox")
			app:open("workspace-clean")
			app:take_events()
			require_client_root(app)

			local min_x = mode == "desktop" and 244 or nil
			app:assert_route("Workspace")
			app:assert_layout_clean()
			ui.quiet(app)

			-- Exclude the first run from the rail.
			local toggle_btn = nil
			for _, el in ipairs(app:elements()) do
				if el.kind == "button" and type(el.text) == "string" and el.text:sub(1, 8) == "Exclude " then
					if min_x == nil or el.x >= min_x then
						toggle_btn = el
						break
					end
				end
			end
			assert(toggle_btn ~= nil, "expected an Exclude run button in the rail")
			app:assert_hittable(toggle_btn.id)
			app:click(toggle_btn.id)
			local events = app:take_events()
			t.equal(#events, 1, "toggle exclude emits one event")
			local toggle = events[1].SetRunWorkspaceExcluded
			assert(toggle ~= nil, "expected SetRunWorkspaceExcluded")
			t.equal(toggle.project, "heiko-agent")
			t.equal(toggle.excluded, true)
			app:assert_layout_clean()

			-- Update from main emits exact intent.
			click_button(app, "Update from main", min_x)
			local update_events = app:take_events()
			t.equal(#update_events, 1, "update from main emits one event")
			assert(update_events[1].UpdateProjectFromMain ~= nil, "expected UpdateProjectFromMain")
			t.equal(update_events[1].UpdateProjectFromMain.project, "heiko-agent")

			if mode == "desktop" then
				assert(find_button(app, "Open terminal", min_x) ~= nil, "desktop exposes Open terminal")
				assert(find_button(app, "Open in editor", min_x) ~= nil, "desktop exposes Open in editor")
			else
				assert(find_button(app, "Open terminal", nil) == nil, "phone omits Open terminal")
				assert(find_button(app, "Open in editor", nil) == nil, "phone omits Open in editor")
			end
			app:assert_layout_clean()
		end
	)
end

t.screen("client_workspace_rail exercises empty no-repos destination and Add repositories", function(app)
	app:desktop()
	app:open("client-inbox")
	app:open("workspace-dirty")
	app:take_events()
	require_client_root(app)

	app:host_update({
		ProjectWorkspace = {
			project = "heiko-agent",
			revision = 500,
		},
	})

	app:assert_route("Workspace")
	t.equal(has_text(app, "No repositories in this project yet.", 244), true, "empty destination copy shown")
	app:assert_layout_clean()
	ui.quiet(app)

	click_button(app, "Add repositories", 244)
	app:assert_route("Repositories")
	assert(find_button(app, "heiko-agent") ~= nil, "original project heiko-agent remains selected")
	ui.quiet(app)
	app:assert_layout_clean()
end)

t.screen("client_workspace_rail preserves legacy native root opt-in boundary", function(app)
	app:desktop()
	app:open("workspace-clean")
	t.equal(app:root().kind, "native", "legacy workspace screen stays on native root without opt-in")
end)
