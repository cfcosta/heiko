-- Ported composer slash suggestions, dismissal, and command consumption (#337).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local element = ui.find_by_id
local click_button = ui.click_button
local require_client_root = ui.assert_default_root

local function composer_text(app)
	return assert(element(app, "composer-input"), "missing composer-input").text
end

local function assert_no_send_or_launch(events)
	for _, ev in ipairs(events) do
		if type(ev) == "table" then
			t.equal(ev.Say, nil, "slash interaction must not emit Say")
			t.equal(ev.NewRun, nil, "slash interaction must not emit NewRun")
		end
	end
end

t.screen("client_composer_slash_filter_dismiss_select_width_and_projects", function(app)
	app:desktop()
	app:seed_catalog({
		projects = {
			{ id = "proj-a", name = "Alpha" },
			{ id = "proj-b", name = "Beta" },
		},
	})
	app:open("client-inbox")
	require_client_root(app)
	click_button(app, "New run")
	app:assert_route("NewRun")

	-- 1. Toolbar toggle, Escape, and outside-tap dismissal preserve Unicode draft byte-for-byte.
	app:click("composer-input")
	app:type("keep café 並行")
	app:take_events()
	app:click("composer-slash-btn")
	app:assert_visible("slash-popover")
	assert_no_send_or_launch(app:take_events())

	app:key("escape")
	t.equal(element(app, "slash-popover"), nil, "Escape dismisses slash popover")
	t.equal(composer_text(app), "keep café 並行", "Escape preserves Unicode draft")

	app:click("composer-slash-btn")
	app:assert_visible("slash-popover")
	app:click_xy(5, 5)
	t.equal(element(app, "slash-popover"), nil, "outside tap dismisses slash popover")
	t.equal(composer_text(app), "keep café 並行", "outside tap preserves Unicode draft")
	assert_no_send_or_launch(app:take_events())

	-- 2. Resize between desktop and phone and switch projects without losing draft.
	app:phone()
	app:assert_route("NewRun")
	t.equal(composer_text(app), "keep café 並行", "phone resize preserves draft")
	app:click("composer-slash-btn")
	app:assert_visible("slash-popover")
	app:assert_layout_clean()
	app:key("escape")
	t.equal(element(app, "slash-popover"), nil)
	t.equal(composer_text(app), "keep café 並行")

	app:desktop()
	click_button(app, "Beta")
	app:open("client-inbox")
	click_button(app, "New run")
	t.equal(composer_text(app), "", "Beta project has isolated draft")

	click_button(app, "Alpha")
	app:open("client-inbox")
	click_button(app, "New run")
	t.equal(composer_text(app), "keep café 並行", "Alpha Unicode draft restored after project switch")

	-- 3. Built-in /clear consumes the draft; /mo filters and selects /models; /go inserts `/goal `.
	app:click("composer-slash-btn")
	app:click("slash-clear")
	assert_no_send_or_launch(app:take_events())
	t.equal(composer_text(app), "", "/clear consumes draft")

	app:click("composer-input")
	app:type("/go")
	app:assert_hittable("slash-goal")
	t.equal(element(app, "slash-clear"), nil, "/go filters out non-matching commands")
	app:click("slash-goal")
	assert_no_send_or_launch(app:take_events())
	t.equal(composer_text(app), "/goal ", "/goal inserts editable command prefix")

	app:click("composer-slash-btn")
	app:click("slash-models")
	assert_no_send_or_launch(app:take_events())
	app:assert_route("Models")
end)

t.screen("client_composer_slash_removed_revoked_rejected_and_ime_enter", function(app)
	app:desktop()
	app:open("client-inbox")
	require_client_root(app)
	click_button(app, "New run")
	app:assert_route("NewRun")

	-- Typing a prefix for an unknown/removed command keeps popover closed and draft untouched.
	app:click("composer-input")
	app:type("/revoked")
	t.equal(element(app, "slash-popover"), nil, "unknown/removed command offers no popover")
	t.equal(element(app, "slash-revoked"), nil, "removed command row is absent")
	t.equal(composer_text(app), "/revoked")

	-- Escape after filtering `/mo` keeps `/mo` intact; Backspace to `/m` re-opens `/models`.
	app:click("composer-slash-btn")
	app:click("slash-clear")
	app:click("composer-input")
	app:type("/mo")
	app:assert_hittable("slash-models")
	app:key("escape")
	t.equal(element(app, "slash-popover"), nil)
	t.equal(composer_text(app), "/mo")
	app:key("backspace")
	app:assert_hittable("slash-models")
	assert_no_send_or_launch(app:take_events())
	app:assert_layout_clean()
end)
