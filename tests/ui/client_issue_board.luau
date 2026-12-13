-- Ported Issues board, list, filters, counts, and contributed view switcher.
local heiko = require("heiko")
local t = heiko.test

local function find_button(app, label, min_x)
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == label and (min_x == nil or el.x >= min_x) then
			return el
		end
	end
	return nil
end

local function click_button(app, label, min_x)
	local el = find_button(app, label, min_x)
	assert(el ~= nil, "missing button " .. label)
	app:click(el.id)
	return el
end

local function has_text(app, expected, min_x)
	for _, el in ipairs(app:elements()) do
		if el.text == expected and (min_x == nil or el.x >= min_x) then
			return true
		end
	end
	return false
end

local function require_client_root(app)
	local root = app:root()
	t.equal(root.kind, "luau", "expected Luau client root")
	t.equal(root.owner.package, "heiko-default-root", "expected bundled default root owner")
	t.equal(root.owner.contribution, "window", "expected window contribution")
	t.equal(root.body_adapter, false, "Issues screen must not fall back to legacy body adapter")
end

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
			local col_label = mode == "phone" and "In progress (3)" or "In progress"
			click_button(app, col_label, min_x)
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

			app:click("issue-back-btn")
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
			assert(graph_route:find('"project": "heiko-agent"', 1, true), "exact graph project param: " .. graph_route)
			require_client_root(app)
			t.equal(#app:take_events(), 0, "opening Graph emits no stray workspace events")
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
	app:click("issue-back-btn")
	require_client_root(app)
	app:assert_hittable("move-confirm-mv-1")
	app:click("move-confirm-mv-1")
	local matched = false
	for _, event in ipairs(app:take_events()) do
		local act = type(event) == "table" and event.PluginAct or nil
		local action = act and act.action
		if act and act.plugin == "heiko-luau-plugins" and action.act == "project_action"
			and action.plugin == "heiko-issues" and action.action == "confirm" and action.args.move == "mv-1" then
			matched = true
		end
	end
	t.equal(matched, true, "confirming proposed move emits the exact domain PluginAct")
	t.equal(has_text(app, "No issues in this project.", 244), false, "board issues remain visible")
end)

t.screen("client_issue_board preserves legacy native root opt-in boundary", function(app)
	app:desktop()
	app:open("issues-board")
	t.equal(app:root().kind, "native", "legacy issues screen stays on native root without opt-in")
end)
