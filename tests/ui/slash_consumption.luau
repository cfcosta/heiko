local t = require("heiko").test
local ui = require("ui")
local fixtures = require("fixtures")
local draft = ui.composer_text
local g = t.gen

local function inspect_commands(app)
	for _, event in ipairs(app:take_events()) do
		if type(event) == "table" then
			t.equal(event.Say, nil)
		end
	end
end

local function consume(app, phone, command, token, keyboard)
	if phone then app:phone() else app:desktop() end
	fixtures.seed_alpha(app)
	fixtures.seed_waiting(app, "run-a", "Alpha run", "Initial prompt")
	ui.open_conversation(app, "Alpha run")
	app:click("composer-input")
	app:type(token)
	app:take_events()
	if keyboard then app:key("enter") else app:click("slash-" .. command) end
	inspect_commands(app)
	if command == "models" then
		app:assert_route("Models")
	else
		app:assert_route('Run(RunId("run-a"))')
		t.equal(draft(app), "")
		ui.click_button(app, "Issues")
	end
	ui.open_conversation(app, "Alpha run")
	t.equal(draft(app), "")
	-- A later host update reprojects workspace state into the editor.
	app:seed_run({ id = "other", title = "Other run", owner = "agent-0199b283-f06a-722b-8c75-476700ee1000" })
	t.equal(draft(app), "")
end

for _, mode in ipairs({ "desktop", "phone" }) do
	for _, command in ipairs({ "clear", "models" }) do
		t.screen(mode .. " slash suggestion consumes /" .. command .. " across navigation", function(app)
			consume(app, mode == "phone", command, "/", false)
		end)
	end
end

t.screen_property("slash click and Enter consume the same source draft", function(draw, app)
	local phone = draw(g.booleans())
	local command = draw(g.sampled_from({ "clear", "models" }))
	local keyboard = draw(g.booleans())
	local length = keyboard and #command or draw(g.integers({ min = 0, max = #command }))
	consume(app, phone, command, "/" .. string.sub(command, 1, length), keyboard)
end, { cases = 12 })

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("slash_submission_target " .. mode .. " forwards one command with the exact prompt", function(app)
		app[mode](app)
		local target
		app:open("run")
		target = string.match(app:route(), '^Run%(RunId%("(.-)"%)%)$')
		t.equal(type(target), "string")
		local prompt = "/plan  preserve café"
		app:click("composer-input")
		app:type(prompt)
		app:take_events()
		app:key("enter")
		local sends = {}
		for _, event in ipairs(app:take_events()) do
			if event.Say then table.insert(sends, event.Say) end
		end
		t.equal(#sends, 1)
		t.equal(sends[1].run, target)
		t.equal(sends[1].text, prompt)
		t.equal(type(sends[1].request), "string")
		t.equal(#app:take_events(), 0)
	end)
end
