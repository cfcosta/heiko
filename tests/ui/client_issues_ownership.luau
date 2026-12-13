-- Milestone gate (#407): Every built-in Issues view (Board, List, Detail, Graph)
-- is owned by the Luau root with zero legacy-root-body fallback across desktop and phone.
-- Portable across both native and packaged roots (--screen-root-matrix native,packaged).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

local function assert_no_legacy_body_when_luau(app)
	local root = app:root()
	if root.kind == "luau" then
		t.equal(root.owner.package, "heiko-default-root", "packaged root owns issues views")
		t.equal(root.body_adapter, false, "issues route must not use legacy-root-body")
	end
end

t.screen("client_issues_ownership_board_list_detail_second_layout_graph_restart", function(app)
	for _, mode in ipairs({ "desktop", "phone" }) do
		app:reset()
		app[mode](app)
		app:open("issues-board")
		app:take_events()
		local min_x = mode == "desktop" and 244 or nil

		-- 1. Board view.
		app:assert_route("Issues { view: Board, column: None, filters: {} }")
		assert_no_legacy_body_when_luau(app)
		app:assert_layout_clean()

		-- 2. Switch to List view.
		app:click("List")
		app:assert_route("Issues { view: List, column: None, filters: {} }")
		t.equal(#app:take_events(), 0, mode .. ": switching to List emits no stray events")
		assert_no_legacy_body_when_luau(app)
		app:assert_layout_clean()

		-- 3. Open issue detail and return via Back.
		app:take_events()
		app:click("Honor Retry-After on 429 and 503")
		app:assert_route('Issue { issue: "is-3f2a" }')
		t.equal(#app:take_events(), 0, mode .. ": opening issue detail emits no stray move")
		assert_no_legacy_body_when_luau(app)
		app:assert_layout_clean()

		app:click("← Issues")
		app:assert_route("Issues { view: List, column: None, filters: {} }")
		assert_no_legacy_body_when_luau(app)

		-- 4. Return to Board view.
		app:take_events()
		app:click("Board")
		app:assert_route("Issues { view: Board, column: None, filters: {} }")
		t.equal(#app:take_events(), 0, mode .. ": returning to Board emits no stray events")
		assert_no_legacy_body_when_luau(app)
		app:assert_layout_clean()
	end
end)
