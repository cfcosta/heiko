local fixtures = require("fixtures")
local t = require("heiko").test
local ui = require("ui")
local g = t.gen
local element = ui.find_by_id

local function start(app, phone)
	if phone then app:phone() else app:desktop() end
	fixtures.seed_alpha_beta(app)
	fixtures.seed_waiting(app, "run-a", "Alpha run", "Initial prompt")
	fixtures.seed_waiting(app, "run-b", "Beta run", "Initial prompt")
	ui.open_conversation(app, "Alpha run")
end

for _, viewport in ipairs({ "desktop", "phone" }) do
	t.screen(viewport .. " slash toolbar dismissal preserves a Unicode draft", function(app)
		start(app, viewport == "phone")
		app:click("composer-input")
		app:type("keep café 並行")
		app:take_events()
		app:click("composer-slash-btn")
		app:assert_visible("slash-popover")
		app:assert_layout_clean()
		t.equal(#app:take_events(), 0)
		app:key("escape")
		t.equal(element(app, "slash-popover"), nil)
		app:click("composer-slash-btn")
		app:click_xy(5, 5)
		t.equal(element(app, "slash-popover"), nil)
		t.equal(#app:take_events(), 0)
		ui.click_button(app, "Issues")
		ui.open_conversation(app, "Alpha run")
		t.equal(element(app, "composer-input").text, "keep café 並行")
	end)
end

t.screen("typing a slash filters suggestions and Escape keeps the input", function(app)
	start(app, false)
	app:click("composer-input")
	app:type("/mo")
	app:assert_hittable("slash-models")
	t.equal(element(app, "slash-clear"), nil)
	app:key("escape")
	t.equal(element(app, "slash-popover"), nil)
	t.equal(element(app, "composer-input").text, "/mo")
	app:key("backspace")
	app:assert_hittable("slash-models")
end)

t.screen("a command nobody offers opens no menu and stays in the draft", function(app)
	start(app, false)
	app:click("composer-input")
	app:type("/revoked")
	t.equal(element(app, "slash-popover"), nil)
	t.equal(element(app, "composer-input").text, "/revoked")
end)

t.screen_machine("slash toolbar preserves drafts across dismissal, resize and sessions", {
	init = function(draw, app)
		local phone = draw(g.booleans())
		start(app, phone)
		return { app = app, phone = phone, run = "Alpha run", drafts = {}, open = false }
	end,
	steps = 12,
	invariant = function(m)
		t.equal(element(m.app, "composer-input").text, m.drafts[m.run] or "")
		t.equal(element(m.app, "slash-popover") ~= nil, m.open)
	end,
	rules = {
		edit = function(m, draw)
			t.assume(not m.open and m.drafts[m.run] == nil)
			local value = draw(g.sampled_from({ "work", "café", "ação" }))
			m.app:click("composer-input")
			m.app:type(value)
			m.drafts[m.run] = value
		end,
		toggle = function(m)
			m.app:take_events()
			m.app:click("composer-slash-btn")
			t.equal(#m.app:take_events(), 0)
			m.open = not m.open
		end,
		escape = function(m)
			t.assume(m.open)
			m.app:key("escape")
			m.open = false
		end,
		resize = function(m)
			if m.phone then m.app:desktop() else m.app:phone() end
			m.phone = not m.phone
		end,
		switch = function(m)
			m.run = if m.run == "Alpha run" then "Beta run" else "Alpha run"
			ui.open_conversation(m.app, m.run)
			m.open = false
		end,
		submit = function(m)
			t.assume(not m.open and m.drafts[m.run] ~= nil)
			m.app:take_events()
			m.app:click("composer-submit")
			local sent = ui.events(m.app, "Say")
			t.equal(#sent, 1)
			t.equal(sent[1].text, m.drafts[m.run])
			t.equal(sent[1].run, if m.run == "Alpha run" then "run-a" else "run-b")
			m.drafts[m.run] = nil
		end,
	},
}, { cases = 12 })
