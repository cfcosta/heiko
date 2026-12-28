-- Ported Issues board, list, filters, counts, and contributed view switcher.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.has_text, ui.assert_default_root

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_issue_board " .. mode .. " picks column and filter, switches to List, opens issue, Back, and Graph",
		function(app)
			app[mode](app)
			app:open("client-inbox")
			app:open("issues-board")
			app:take_events()
			require_client_root(app)

			local min_x = mode == "desktop" and 244 or nil
			app:assert_route("Issues { view: Board, column: None, filters: {} }")
			app:assert_layout_clean()

			-- Verify layout-specific grouping and widths.
			if mode == "desktop" then
				local ready = find_button(app, "Ready", min_x)
				local in_progress = find_button(app, "In progress", min_x)
				assert(ready ~= nil and in_progress ~= nil, "desktop renders column headers")
				t.equal(in_progress.x > ready.x, true, "desktop kanban columns sit side-by-side")
				-- Both Ready and In progress issues are visible together on desktop.
				assert(find_button(app, "Jitter on top of the hint", min_x) ~= nil, "Ready issue visible")
				assert(find_button(app, "Honor Retry-After on 429 and 503", min_x) ~= nil, "In progress issue visible")
				-- Narrow desktop width wraps columns cleanly without overflow.
				app:resize(720, 600)
				app:assert_layout_clean()
				app:desktop()
			else
				-- Phone renders a single column at a time: Ready is the default first column.
				assert(find_button(app, "Jitter on top of the hint", nil) ~= nil, "default Ready column issue visible")
				assert(
					find_button(app, "Honor Retry-After on 429 and 503", nil) == nil,
					"phone single-column mode hides other columns' issues"
				)
			end

			-- Pick column "In progress" and toggle filter "All done".
			if mode == "phone" then
				-- The phone's column tab says how many issues it has, in a
				-- badge inside the tab.
				local tab = find_button(app, "In progress", nil)
				assert(tab ~= nil, "In progress column tab")
				local counted = false
				for _, el in ipairs(app:elements()) do
					if
						el.kind == "text"
						and el.text == "3"
						and el.x >= tab.x
						and el.x + el.w <= tab.x + tab.w
						and el.y >= tab.y
						and el.y + el.h <= tab.y + tab.h
					then
						counted = true
					end
				end
				assert(counted, "In progress tab shows its count of 3")
			end
			click_button(app, "In progress", min_x)
			app:assert_route('Issues { view: Board, column: Some("in_progress"), filters: {} }')
			t.equal(#app:take_events(), 0, "column selection emits no stray workspace or move events")

			if mode == "phone" then
				assert(
					find_button(app, "Honor Retry-After on 429 and 503", nil) ~= nil,
					"selecting In progress shows its issues on phone"
				)
				assert(
					find_button(app, "Jitter on top of the hint", nil) == nil,
					"Ready issues are hidden when In progress is selected on phone"
				)
			end

			click_button(app, "All done", min_x)
			app:assert_route('Issues { view: Board, column: Some("in_progress"), filters: {"done"} }')
			t.equal(#app:take_events(), 0, "filter toggle emits no stray workspace events")
			app:assert_layout_clean()

			-- Switch to List while preserving selected column and active filters.
			click_button(app, "List", min_x)
			app:assert_route('Issues { view: List, column: Some("in_progress"), filters: {"done"} }')
			require_client_root(app)
			assert(find_button(app, "Honor Retry-After on 429 and 503", min_x) ~= nil, "issue visible in List")
			app:assert_layout_clean()

			-- Open an issue, verify zero move/host events, and return via Back.
			app:take_events()
			click_button(app, "Honor Retry-After on 429 and 503", min_x)
			app:assert_route('Issue { issue: "is-3f2a" }')
			t.equal(#app:take_events(), 0, "selecting an issue never dispatches a move")

			click_button(app, "← Issues", min_x)
			app:assert_route('Issues { view: List, column: Some("in_progress"), filters: {"done"} }')
			require_client_root(app)
			app:assert_layout_clean()

			-- Switch to contributed Graph view and verify exact contributed page parameters.
			app:take_events()
			click_button(app, "Graph", min_x)
			local graph_route = app:route()
			assert(graph_route:find('plugin: "heiko-luau-plugins"', 1, true), "exact graph plugin: " .. graph_route)
			assert(graph_route:find('page: "luau-plugins"', 1, true), "exact graph page: " .. graph_route)
			assert(graph_route:find('"entry": "heiko-issues"', 1, true), "exact graph entry param: " .. graph_route)
			assert(graph_route:find('"page": "board"', 1, true), "exact graph board param: " .. graph_route)
			assert(graph_route:find('"view": "graph"', 1, true), "exact graph view param: " .. graph_route)
			assert(graph_route:find('"project": "personal"', 1, true), "exact graph project param: " .. graph_route)
			require_client_root(app)
			local events = app:take_events()
			t.equal(#events, 1, "opening Graph only fetches the contributed page")
			local fetch = assert(events[1].PluginFetch, "Graph must fetch its plugin page")
			t.equal(fetch.plugin, "heiko-luau-plugins")
			t.equal(fetch.action.act, "page")
			t.equal(fetch.action.plugin, "heiko-issues")
			t.equal(fetch.action.page, "board")
			t.equal(fetch.action.params, {
				entry = "heiko-issues",
				page = "board",
				project = "personal",
				view = "graph",
			})
			app:assert_layout_clean()

			-- Back from Graph restores the exact Issues route (List, column, filters).
			click_button(app, "Back", min_x)
			app:assert_route('Issues { view: List, column: Some("in_progress"), filters: {"done"} }')
			require_client_root(app)
			app:assert_layout_clean()
		end
	)
end

t.screen("client_issue_board keeps proposed moves separate from issue selection and preserves native opt-in boundary", function(app)
	app:desktop()
	app:open("client-inbox")
	app:open("issues-proposed")
	app:take_events()
	require_client_root(app)

	-- Selecting an issue opens detail without dispatching any proposed move.
	click_button(app, "Honor Retry-After on 429 and 503", 244)
	app:assert_route('Issue { issue: "is-3f2a" }')
	t.equal(#app:take_events(), 0, "issue selection does not dispatch proposed moves")

	-- Returning to board still shows the mounted proposed move controls and dispatches exact move action.
	click_button(app, "← Issues", 244)
	require_client_root(app)
	app:assert_hittable("move-confirm-mv-1")
	app:click("move-confirm-mv-1")
	local matched = false
	for _, event in ipairs(app:take_events()) do
		local act = type(event) == "table" and event.PluginAct or nil
		local action = act and act.action
		if act and act.plugin == "heiko-luau-plugins" and action.act == "page_action" and action.scope.owner == "personal"
			and action.plugin == "heiko-issues" and action.action == "confirm" and action.args.move == "mv-1" then
			matched = true
		end
	end
	t.equal(matched, true, "confirming proposed move emits the exact domain PluginAct")
	t.equal(has_text(app, "No issues in this project.", 244), false, "board issues remain visible")
end)

t.screen("client_issue_board opens directly on bundled client root", function(app)
	app:desktop()
	app:open("issues-board")
	require_client_root(app)
	app:assert_layout_clean()
end)

t.screen("browsing personal plugins keeps the local tracker installed", function(app)
	for _, page in { "plugins-yours", "plugins-yours-entry" } do
		app:open(page)
		app:open("issues-board")
		require_client_root(app)
		app:assert_text("Jitter on top of the hint")
	end
end)

local fixtures = require("fixtures")
for _, page in { "issues-board", "issue" } do
	t.screen("an open " .. page .. " handles a missing plugin", function(app)
		app:open(page)
		require_client_root(app)
		app:host_update(fixtures.catalog({
			plugins = { { name = "heiko-chatgpt", description = "Other", ui = true } },
		}))
		require_client_root(app)
		app:assert_text("This page is unavailable.")
		t.equal(find_button(app, "New issue"), nil)
		app:assert_layout_clean()
	end)
end
