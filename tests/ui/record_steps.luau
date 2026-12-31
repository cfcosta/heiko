-- Records and steps lead to each other (ADR 0093). The demo's `sales`
-- pressed the Customers app twice: it added Tern Studio and moved Orbit
-- Freight's follow-up.
local t = require("heiko").test
local ui = require("ui")

local ORBIT_FACE = "sales changed Orbit Freight. Show the step"
local ORBIT_STEP = "changed-call_follow_up/2-Orbit Freight"

local function open(app, screen, width)
	app:desktop()
	app:resize(width, 900)
	app:open(screen)
end

-- Something drawn inside the part with this key.
local function inside(app, key)
	return ui.find_element(app, function(el)
		return el.id ~= nil and string.find(el.id, key .. "/", 1, true) ~= nil
	end) ~= nil
end

t.screen("record_steps only the records an agent changed last carry its face", function(app)
	open(app, "app", 1440)
	local faces = 0
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.find(el.text, "sales changed", 1, true) then faces += 1 end
	end
	t.equal(faces, 2)
	ui.assert_button_hittable(app, ORBIT_FACE)
	ui.assert_button_hittable(app, "sales changed Tern Studio. Show the step")
	app:assert_layout_clean()
end)

t.screen("record_steps a record and its step lead to each other", function(app)
	open(app, "app", 1440)
	ui.click_button(app, ORBIT_FACE)
	t.equal(inside(app, "shown-step-call_follow_up-1"), true)
	app:click(ORBIT_STEP)
	t.equal(inside(app, "client-reveal-customer-2-1"), true)
	-- A second visit scrolls to it again, and the app stops showing the
	-- record once the person goes on.
	ui.click_button(app, ORBIT_FACE)
	t.equal(inside(app, "shown-step-call_follow_up-2"), true)
	t.equal(inside(app, "client-reveal-customer-2-1"), false)
	app:assert_layout_clean()
end)

t.screen("record_steps a step opens the page of its record", function(app)
	open(app, "app", 1440)
	ui.click_button(app, "Pipeline")
	app:click(ORBIT_STEP)
	app:assert_text("8 customers")
	t.equal(inside(app, "client-reveal-customer-2-1"), true)
end)

for _, case in ipairs({ { width = 1440, both = true }, { width = 1000, both = false } }) do
	t.screen("record_steps the hidden half shows itself at " .. case.width, function(app)
		open(app, "app-alone", case.width)
		t.equal(ui.find_by_id(app, ORBIT_STEP), nil)
		ui.click_button(app, ORBIT_FACE)
		app:assert_visible(ORBIT_STEP)
		t.equal(ui.find_button(app, ORBIT_FACE) ~= nil, case.both)
		app:open("app-chat")
		ui.assert_button_absent(app, ORBIT_FACE)
		app:click(ORBIT_STEP)
		ui.assert_button_hittable(app, ORBIT_FACE)
		t.equal(ui.find_by_id(app, ORBIT_STEP) ~= nil, case.both)
	end)
end

t.screen("record_steps a phone goes to the session and back", function(app)
	app:phone()
	app:open("app")
	local face = assert(ui.find_button(app, ORBIT_FACE))
	app:scroll_into_view(face.id)
	ui.click_button(app, ORBIT_FACE)
	ui.assert_button_absent(app, ORBIT_FACE)
	app:assert_text("Orbit want to talk about the pilot. Remind me on Saturday.")
	t.equal(inside(app, "client-reveal-step-call_follow_up-1"), true)
	ui.click_button(app, "Orbit Freight")
	t.equal(inside(app, "client-reveal-customer-2-1"), true)
	ui.assert_button_hittable(app, ORBIT_FACE)
end)
