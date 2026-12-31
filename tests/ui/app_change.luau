local t = require("heiko").test
local ui = require("ui")

local SESSION = "Proposed to sales. All 10 tests pass."

local function open(app, width: number?)
	app:resize(width or 1440, 900)
	app:open("app-change")
end

t.screen("app_change shows the app until the person opens the change", function(app)
	open(app)
	app:assert_text("Closed won share")
	ui.assert_button_hittable(app, "New")
	ui.click_button(app, "New")
	app:assert_text("Open value by stage (USD)")
	app:assert_text(SESSION)
	ui.assert_button_hittable(app, "Publish")
	-- The buttons of a new version do nothing, and say so.
	ui.click_button(app, "Add customer")
	app:assert_text("Publish this version to use its buttons.")
	t.equal(#ui.plugin_actions(app, "heiko-agents"), 0)
	ui.click_button(app, "Pipeline")
	app:assert_text("Pipeline value by stage")
	ui.assert_button_hittable(app, "Dismiss")
	ui.click_button(app, "Now")
	ui.assert_button_absent(app, "Dismiss")
	app:assert_text("Pipeline value by stage")
	app:assert_layout_clean()
end)

t.screen("app_change shows the code and the tests", function(app)
	open(app)
	ui.click_button(app, "Code")
	app:assert_text("Proposed by frontend")
	ui.assert_button_hittable(app, "customers.luau")
	app:assert_layout_clean()
	ui.click_button(app, "Tests")
	app:assert_text("10 of 10 tests passed")
	app:assert_text("the chart leaves out won deals and empty stages")
	app:assert_layout_clean()
end)

t.screen("app_change publishes once and waits for the host", function(app)
	open(app)
	ui.click_button(app, "New")
	ui.click_button(app, "Publish")
	local sent = ui.plugin_actions(app, "heiko-agents")
	t.equal(#sent, 1)
	t.equal(json.encode(sent[1]):find("5f0c2b7de1", 1, true) ~= nil, true)
	-- Neither button takes another press until the host has answered.
	for _, label in ipairs({ "Publish", "Dismiss" }) do
		t.equal(assert(ui.find_button(app, label)).id:find("client-disabled", 1, true) ~= nil, true)
	end
end)

t.screen("app_change the step that proposed it leads back to it", function(app)
	open(app)
	ui.click_button(app, "New")
	ui.click_button(app, "Open session")
	app:assert_text(SESSION)
	ui.click_button(app, "Change to Customers")
	app:assert_text("Open value by stage (USD)")
end)

for _, width in ipairs({ 1000, 760 }) do
	t.screen("app_change fits at " .. width, function(app)
		open(app, width)
		for _, side in ipairs({ "New", "Code", "Tests" }) do
			ui.click_button(app, side)
			ui.assert_button_hittable(app, "Publish")
			app:assert_layout_clean()
		end
	end)
end

t.screen("app_change fits a phone", function(app)
	app:phone()
	app:open("app-change")
	for _, side in ipairs({ "New", "Code", "Tests" }) do
		ui.click_button(app, side)
		ui.assert_button_hittable(app, "Publish")
		app:assert_layout_clean()
	end
end)
