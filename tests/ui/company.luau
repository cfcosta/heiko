-- heiko's first page (ADR 0098): the Company app as it is on the first day
-- and on a busy morning. The demo draws the real app's own view.
local t = require("heiko").test
local ui = require("ui")
local g = t.gen

local function open(app, screen, mode, width)
	if mode == "phone" then
		app:phone()
	else
		app:desktop()
		app:resize(width or 1440, 900)
	end
	app:open(screen)
	app:take_events()
end

local function acts(app)
	return ui.pick(app:take_events(), "PluginAct")
end

local function finish(app, sent)
	app:host_update({ PluginActionFinished = { plugin = "heiko-agents", request = sent.request } })
end

-- The page's own button: the sidebar stands left of it.
local function button(app, label, nth)
	local min_x = if app:root().platform == "desktop" and ui.find_button(app, "Back") == nil then 250 else 0
	return assert(ui.find_buttons(app, label, min_x)[nth or 1], "missing button " .. label)
end

local function click(app, label, nth)
	app:scroll_into_view(button(app, label, nth).id)
	app:click(button(app, label, nth).id)
end

local function press(app, label)
	click(app, label)
	local sent = acts(app)
	t.equal(#sent, 1)
	return sent[1]
end

for _, mode in { "desktop", "phone" } do
	t.screen("company " .. mode .. " asks what you do on the first day", function(app)
		open(app, "company-question", mode)
		ui.assert_default_root(app)
		app:assert_text("Hi, I'm ceo. What do you spend most of your time on?")
		app:assert_text("Connect what you use")
		app:assert_layout_clean()
		-- A tile is pressed anywhere on it, and is one button.
		for index, name in { "Building software", "Working with clients", "Just looking around" } do
			local sent = press(app, name)
			t.equal(sent.action.submit.button, index)
			finish(app, sent)
		end
	end)

	t.screen("company " .. mode .. " shows the morning and answers from it", function(app)
		open(app, "company", mode)
		ui.assert_default_root(app)
		app:assert_text("Good morning. Two things need you, and three finished in the last day.")
		for _, words in { "Work", "Next", "Finished", "Tokens", "Plan the week" } do app:assert_text(words) end
		app:assert_layout_clean()
		for index, label in { "Ship it", "Show me first", "Hire", "Not now" } do
			local sent = press(app, label)
			t.equal(sent.action.submit.button, index)
			finish(app, sent)
		end
	end)

	t.screen("company " .. mode .. " leads to the places it names", function(app)
		-- A phone pairs with a computer, which lists its phones.
		local phones = if mode == "phone" then "pair%(" else "phones"
		local places = {
			["company-question"] = {
				{ "Add", 1, "repositories" }, { "Sign in", 1, "repositories" },
				{ "Pair", 1, phones }, { "Add", 2, "plugins" },
			},
			company = {
				{ "Look", 1, "run%(" }, { "Look", 2, "run%(" }, { "Look", 3, "run%(" },
				{ "Open", 1, "customers" }, { "Pair", 1, phones }, { "Add", 1, "plugins" },
			},
		}
		for screen, routes in places do
			local seen = {}
			for _, place in routes do
				open(app, screen, mode)
				click(app, place[1], place[2])
				local now = app:route()
				assert(string.find(string.lower(now), place[3]), screen .. " " .. place[1] .. " opens " .. now)
				assert(place[3] ~= "run%(" or not seen[now], "two lines open " .. now)
				seen[now] = true
				-- Looking somewhere asks the host for nothing.
				t.equal(acts(app), {})
			end
		end
	end)
end

t.screen("company alone has one line to ask in, and the answer opens its chat", function(app)
	open(app, "company")
	t.equal(ui.has_text(app, "ceo answers"), false)
	t.equal(ui.find_by_id(app, "app-answers").text, "ceo answers. Choose another agent")
	local box = ui.find_by_id(app, "app-message")
	local face = ui.find_by_id(app, "app-answers")
	local send = ui.find_by_id(app, "app-send")
	assert(face.x + face.w <= box.x and box.x + box.w <= send.x, "the box is one line")
	app:click("app-message")
	app:type("What is next?")
	app:click("app-send")
	local sent = acts(app)
	t.equal(#sent, 1)
	t.equal(sent[1].action, { act = "app", say = { app = "company", text = "What is next?" } })
	finish(app, sent[1])
	app:assert_text("ceo answers")
	app:assert_layout_clean()
end)

t.screen("company the box grows to say who answers together", function(app)
	open(app, "company")
	app:click("app-message")
	app:type("Is @engineering-lead and @ceo free?")
	app:assert_text("engineering-lead and ceo answer")
	t.equal(ui.find_by_id(app, "app-message").text, "Is @engineering-lead and @ceo free?")
	app:assert_layout_clean()
end)

t.screen_property("company fits any window", function(draw, app)
	local width = draw(g.integers({ min = 340, max = 1920 }))
	open(app, draw(g.sampled_from({ "company", "company-question" })), "desktop", width)
	app:assert_layout_clean()
	for _, el in app:elements() do
		if el.kind == "text" and #(el.text or "") > 4 then
			assert(el.w > 14, (el.text or "") .. " stands as a column of letters at " .. width)
		end
	end
end)
