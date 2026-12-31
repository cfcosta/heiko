-- A person points at a record of an app, and the next message to its agent
-- is about it (ADR 0093).
local t = require("heiko").test
local ui = require("ui")

local ASK = "Ask sales about Orbit Freight"
local LEAVE = "Leave Orbit Freight out of the message"
local REMOVE = "Remove Orbit Freight from the message"

local function open(app, screen, width)
	app:desktop()
	app:resize(width, 900)
	app:open(screen)
end

local function finish(app, sent, failure)
	app:host_update({ PluginActionFinished = { plugin = "heiko-agents", request = sent.request, error = failure } })
end

local function send(app)
	app:click("team-send")
	local acts = ui.pick(app:take_events(), "PluginAct")
	t.equal(#acts, 1)
	return acts[1]
end

t.screen("pointed_records a press on a record puts it in the message and takes it out", function(app)
	open(app, "app", 1440)
	ui.click_button(app, ASK)
	ui.assert_button_hittable(app, REMOVE)
	app:assert_layout_clean()
	ui.click_button(app, LEAVE)
	ui.assert_button_absent(app, REMOVE)
	ui.click_button(app, ASK)
	ui.click_button(app, REMOVE)
	ui.assert_button_absent(app, REMOVE)
	ui.assert_button_hittable(app, ASK)
end)

t.screen("pointed_records a control in a record keeps its own press", function(app)
	open(app, "app", 1440)
	ui.click_button(app, "Orbit Freight")
	ui.assert_button_absent(app, REMOVE)
end)

t.screen("pointed_records the message carries the record until it is sent", function(app)
	open(app, "app", 1440)
	ui.click_button(app, ASK)
	app:take_events()
	-- A record alone asks for nothing.
	app:click("team-send")
	app:assert_text("Write a message first")
	t.equal(#ui.pick(app:take_events(), "PluginAct"), 0)
	app:click("team-message")
	app:type("Move this one to Monday")
	local sent = send(app)
	t.equal(
		sent.action.operation.say,
		'Move this one to Monday\n\n<about>{"app":"customers","page":"Customers",'
			.. '"record":"customer-2","title":"Orbit Freight"}</about>'
	)
	finish(app, sent, "Chat is unavailable")
	ui.assert_button_hittable(app, REMOVE)
	finish(app, send(app))
	ui.assert_button_absent(app, REMOVE)
end)

t.screen("pointed_records a record pointed at while a message goes stays for the next one", function(app)
	open(app, "app", 1440)
	app:click("team-message")
	app:type("Hello")
	local sent = send(app)
	ui.click_button(app, ASK)
	finish(app, sent)
	ui.assert_button_hittable(app, REMOVE)
end)

t.screen("pointed_records a card of a board and an entry of a timeline are records too", function(app)
	open(app, "app", 1440)
	ui.click_button(app, "Pipeline")
	-- The middle of this card is one of its own buttons.
	local card = assert(ui.find_button(app, ASK))
	app:click_xy(card.x + 4, card.y + 4)
	ui.assert_button_hittable(app, REMOVE)
	ui.click_button(app, "Follow-ups")
	ui.assert_button_hittable(app, LEAVE)
end)

t.screen("pointed_records the chat shows itself for the message", function(app)
	open(app, "app-alone", 1440)
	t.equal(ui.find_by_id(app, "team-message"), nil)
	ui.click_button(app, ASK)
	app:assert_visible("team-message")
	ui.assert_button_hittable(app, REMOVE)
end)

t.screen("pointed_records a record in a message leads to its place in the app", function(app)
	open(app, "app", 1440)
	ui.click_button(app, "Pipeline")
	ui.click_button(app, "Show Orbit Freight")
	app:assert_text("8 customers")
	t.equal(ui.find_element(app, function(el)
		return el.id ~= nil and string.find(el.id, "client-reveal-customer-2-1/", 1, true) ~= nil
	end) ~= nil, true)
end)
