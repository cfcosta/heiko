-- Ported run inspector: desktop pane, phone drawer, collapsed Events, run isolation, and opt-in boundary.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local click_button, find_by_id, find_button, has_text = ui.click_button, ui.find_by_id, ui.find_button, ui.has_text

local function setup_catalog(app)
	app:seed_catalog({
		projects = {
			{
				id = "proj-a",
				name = "Alpha",
				repositories = {
					{ id = "repo-1", name = "demo-repo", trunk = "main" },
				},
			},
		},
	})
end

local function has_text_substr(app, needle, min_x, max_x)
	for _, el in ipairs(app:elements()) do
		if
			el.text ~= nil
			and string.find(el.text, needle, 1, true) ~= nil
			and (min_x == nil or el.x >= min_x)
			and (max_x == nil or el.x <= max_x)
		then
			return true
		end
	end
	return false
end

local function click_button_prefix(app, prefix, min_x)
	for _, el in ipairs(app:elements()) do
		if
			el.kind == "button"
			and el.text ~= nil
			and string.sub(el.text, 1, #prefix) == prefix
			and (min_x == nil or el.x >= min_x)
		then
			app:assert_hittable(el.id)
			app:click(el.id)
			return el
		end
	end
	error("missing button with prefix " .. prefix)
end

t.screen("client_inspector renders desktop pane, toggles Events, resizes desktop and phone, and dismisses drawer", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	app:seed_run({
		id = "run-insp",
		title = "Inspector target run",
		project = "proj-a",
		inbox_status = "waiting",
		prompt = "Inspector unique prompt text",
	})

	click_button(app, "Inspector target run", 244)
	click_button(app, "Open the run", 244)
	app:assert_route('Run(RunId("run-insp"))')
	t.equal(app:root().owner.package, "heiko-default-root")

	-- Desktop pane is open by default with Details selected and Events collapsed.
	t.equal(has_text_substr(app, "Status ·", 244, 540), true, "desktop inspector renders status row")
	t.equal(has_text_substr(app, "Agent ·", 244, 540), true, "desktop inspector renders agent row")
	t.equal(has_text_substr(app, "Context ·", 244, 540), true, "desktop inspector renders context row")
	t.equal(has_text_substr(app, "User: Inspector unique prompt text", 244, 540), false, "Events starts collapsed")
	app:assert_layout_clean()

	-- Expand Events in desktop pane and verify bounded event summary renders, then collapse.
	click_button_prefix(app, "Events (", 244)
	t.equal(has_text_substr(app, "User: Inspector unique prompt text", 244, 540), true, "expanding Events shows event summary")
	app:assert_layout_clean()

	click_button_prefix(app, "Events (", 244)
	t.equal(has_text_substr(app, "User: Inspector unique prompt text", 244, 540), false, "collapsing Events hides event summary")

	-- Hide and re-show the desktop inspector pane.
	click_button(app, "Hide", 244)
	t.equal(has_text_substr(app, "Status ·", 244, 540), false, "hiding desktop pane removes details")
	app:assert_layout_clean()

	click_button(app, "Details", 244)
	t.equal(has_text_substr(app, "Status ·", 244, 540), true, "clicking Details re-opens desktop pane")
	app:assert_layout_clean()

	-- Resize to phone: inspector pane disappears and drawer does NOT unexpectedly auto-open.
	app:phone()
	t.equal(find_by_id(app, "client-overlay-inspector-drawer"), nil, "resizing to phone does not auto-open inspector drawer")
	app:assert_layout_clean()

	-- Open phone drawer via Details opener, expand Events, and dismiss with Close.
	click_button(app, "Details")
	app:assert_visible("client-overlay-inspector-drawer")
	t.equal(has_text_substr(app, "Status ·"), true, "phone drawer renders Details rows")
	click_button_prefix(app, "Events (")
	t.equal(has_text_substr(app, "User: Inspector unique prompt text"), true, "phone drawer expands Events")
	app:assert_layout_clean()

	click_button(app, "Close")
	t.equal(find_by_id(app, "client-overlay-inspector-drawer"), nil, "Close dismisses phone inspector drawer")
	app:assert_layout_clean()

	-- Resize back to desktop: desktop pane returns cleanly without lingering overlay.
	app:desktop()
	t.equal(find_by_id(app, "client-overlay-inspector-drawer"), nil, "desktop has no lingering drawer overlay")
	t.equal(has_text_substr(app, "Status ·", 244, 540), true, "desktop pane restores after resize")
	app:assert_layout_clean()
end)

t.screen("client_inspector isolates switched runs, keeps composer working, and preserves opt-in boundary", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	app:seed_run({
		id = "run-secret-a",
		title = "Secret Alpha",
		project = "proj-a",
		inbox_status = "waiting",
		prompt = "alpha-private-secret-output",
	})
	app:seed_run({
		id = "run-clean-b",
		title = "Clean Beta",
		project = "proj-a",
		inbox_status = "waiting",
		prompt = "beta-visible-prompt",
	})

	click_button(app, "Secret Alpha", 244)
	click_button(app, "Open the run", 244)
	app:assert_route('Run(RunId("run-secret-a"))')
	click_button_prefix(app, "Events (", 244)
	t.equal(has_text_substr(app, "alpha-private-secret-output", 244, 540), true, "run A events show run A prompt")

	-- Switch to run B via sidebar: no private output from run A leaks into run B inspector.
	click_button(app, "Clean Beta")
	app:assert_route('Run(RunId("run-clean-b"))')
	t.equal(has_text_substr(app, "alpha-private-secret-output"), false, "no private output from run A leaks into run B")
	t.equal(has_text_substr(app, "beta-visible-prompt", 244, 540), true, "run B inspector shows run B event")
	app:assert_layout_clean()

	-- Composer remains usable after inspector interaction and run switch.
	app:click("composer-input")
	app:type("Follow up on beta")
	app:take_events()
	app:click("composer-submit")
	local events = app:take_events()
	local said = nil
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.Say ~= nil then
			said = ev.Say
		end
	end
	t.equal(said ~= nil, true, "composer still emits Say after run switch")
	t.equal(said.run, "run-clean-b", "Say targets active run B")
	t.equal(said.text, "Follow up on beta", "Say carries typed text")
end)

t.screen("client_inspector preserves legacy opt-in boundary on native screen", function(app)
	app:desktop()
	app:open("new")
	t.equal(app:root().kind, "native", "legacy screen stays on native root")
end)
