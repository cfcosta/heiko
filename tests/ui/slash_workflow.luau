local t = require("heiko").test
local g = t.gen

local function element(app, id)
	for _, item in ipairs(app:elements()) do
		if item.id == id then return item end
	end
	return nil
end

local function choose_project(model, project)
	local app = model.app
	if model.phone then
		app:click("btn-search")
		app:type(project)
		app:click("search-project-" .. project)
	else
		app:click("project-" .. project)
	end
	app:click(model.phone and "phone-new-run-btn" or "nav-new-run")
	model.project = project
	model.open = false
end

for _, viewport in ipairs({ "desktop", "phone" }) do
	t.screen(viewport .. " slash toolbar dismissal preserves a Unicode draft", function(app)
		app[viewport](app)
		app:open("new-run")
		app:click("composer-input")
		app:type("keep café")
		app:take_events()
		app:click("composer-slash-btn")
		app:assert_visible("slash-popover")
		t.equal(#app:take_events(), 0)
		app:key("escape")
		t.equal(element(app, "slash-popover"), nil)
		app:click("composer-slash-btn")
		app:click_xy(5, 5)
		t.equal(element(app, "slash-popover"), nil)
		t.equal(#app:take_events(), 0)
		app:click(viewport == "phone" and "tab-inbox" or "nav-inbox")
		app:click(viewport == "phone" and "phone-new-run-btn" or "nav-new-run")
		t.equal(element(app, "composer-input").text, "keep café")
	end)
end

t.screen("typing a slash filters suggestions and Escape keeps the input", function(app)
	app:open("new-run")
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

t.screen_machine("slash toolbar preserves drafts across dismissal, resize and projects", {
	init = function(draw, app)
		local phone = draw(g.booleans())
		if phone then app:phone() else app:desktop() end
		app:open("new-run")
		return { app = app, phone = phone, project = "heiko-agent", drafts = {}, open = false }
	end,
	steps = 12,
	invariant = function(m)
		m.app:assert_route("NewRun")
		t.equal(element(m.app, "composer-input").text, m.drafts[m.project] or "")
		t.equal(element(m.app, "slash-popover") ~= nil, m.open)
	end,
	rules = {
		edit = function(m, draw)
			t.assume(not m.open and m.drafts[m.project] == nil)
			local value = draw(g.sampled_from({ "work", "café", "ação" }))
			m.app:click("composer-input")
			m.app:type(value)
			m.drafts[m.project] = value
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
			choose_project(m, m.project == "heiko-agent" and "docbert" or "heiko-agent")
		end,
		submit = function(m)
			t.assume(not m.open and m.drafts[m.project] ~= nil)
			m.app:take_events()
			m.app:click("composer-submit")
			local launches = {}
			for _, event in ipairs(m.app:take_events()) do
				if type(event) == "table" and event.NewRun then table.insert(launches, event.NewRun) end
			end
			t.equal(#launches, 1)
			t.equal(launches[1].prompt, m.drafts[m.project])
			t.equal(launches[1].project, m.project)
			m.drafts[m.project] = nil
		end,
	},
}, { cases = 12 })
