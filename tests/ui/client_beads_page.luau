-- Ported Beads import and export view without exposing the project store (issue #333).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, find_by_id, require_client_root =
	ui.find_button, ui.click_button, ui.find_by_id, ui.assert_default_root

local SAMPLE_JSONL = '{"id":"is-101","title":"Synthetic import","status":"open","priority":2,"issue_type":"task","created_at":"2026-11-03T14:00:00Z","updated_at":"2026-11-03T14:00:00Z"}'

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_beads_page " .. mode .. " opens Beads view, refreshes export, confirms scoped import once, and stays layout-clean",
		function(app)
			app[mode](app)
			app:open("client-inbox")
			app:open("issues-board")
			app:take_events()
			require_client_root(app)

			local min_x = mode == "desktop" and 244 or nil

			-- Open the contributed Beads view from the Issues board.
			click_button(app, "Beads", min_x)
			local route = app:route()
			assert(route:find('plugin: "heiko-luau-plugins"', 1, true), "exact beads plugin route: " .. route)
			assert(route:find('"entry": "heiko-issues"', 1, true), "exact beads entry param: " .. route)
			assert(route:find('"page": "board"', 1, true), "exact beads board param: " .. route)
			assert(route:find('"view": "beads"', 1, true), "exact beads view param: " .. route)
			assert(route:find('"project": "heiko-agent"', 1, true), "exact beads project param: " .. route)
			require_client_root(app)
			app:assert_text("Beads")
			app:assert_text("Export")
			app:assert_text("Import")
			app:assert_text("Target project:")
			app:assert_layout_clean()

			-- Refresh export requests a bounded host read once for this revision.
			app:take_events()
			click_button(app, "Refresh export", min_x)
			local fetches = ui.events(app, "PluginFetch")
			t.equal(#fetches, 1, "Refresh export emits exactly one bounded PluginFetch")
			t.equal(fetches[1].plugin, "heiko-luau-plugins")
			t.equal(fetches[1].action.plugin, "heiko-issues")
			t.equal(fetches[1].action.params.view, "beads")
			t.equal(fetches[1].action.params.project, "heiko-agent")

			-- Clicking Refresh export again on the same revision emits no duplicate fetch.
			click_button(app, "Refresh export", min_x)
			t.equal(#ui.events(app, "PluginFetch"), 0, "duplicate Refresh export on same revision is suppressed")

			-- Submitting empty input fails locally without emitting any PluginAct.
			app:take_events()
			click_button(app, "Import JSONL", min_x)
			t.equal(#ui.events(app, "PluginAct"), 0, "empty import emits zero PluginAct events")
			app:assert_text("Paste Beads JSONL before importing.")

			-- Type JSONL into the native multiline import input, arm confirmation, cancel (preserving input), then confirm.
			local input = assert(find_by_id(app, "beads-import-input"), "native beads-import-input slot mounted")
			app:click(input.id)
			app:type(SAMPLE_JSONL)

			app:take_events()
			click_button(app, "Import JSONL", min_x)
			t.equal(#ui.events(app, "PluginAct"), 0, "arming import confirmation emits zero PluginAct events")
			app:assert_text("Import 1 line into project heiko-agent?")
			app:assert_layout_clean()

			-- Cancel preserves input and returns to idle without emitting PluginAct.
			click_button(app, "Cancel", min_x)
			t.equal(#ui.events(app, "PluginAct"), 0, "cancelling import emits zero PluginAct events")

			-- Re-arm and confirm: emits exactly one project-scoped heiko-issues import PluginAct.
			click_button(app, "Import JSONL", min_x)
			app:assert_text("Import 1 line into project heiko-agent?")
			click_button(app, "Confirm import", min_x)

			local acts = ui.events(app, "PluginAct")
			t.equal(#acts, 1, "confirming import emits exactly one PluginAct")
			t.equal(acts[1].plugin, "heiko-luau-plugins")
			t.equal(acts[1].action.act, "project_action")
			t.equal(acts[1].action.plugin, "heiko-issues")
			t.equal(acts[1].action.project, "heiko-agent")
			t.equal(acts[1].action.action, "import")
			t.equal(acts[1].action.args.text, SAMPLE_JSONL)
			assert(find_button(app, "Confirm import", min_x) == nil, "Confirm import hidden while submitting")
			app:assert_layout_clean()
		end
	)
end

t.screen("client_beads_page preserves legacy native root opt-in boundary", function(app)
	app:desktop()
	app:open("issues-board")
	t.equal(app:root().kind, "native", "legacy issues screen stays on native root without opt-in")
end)
