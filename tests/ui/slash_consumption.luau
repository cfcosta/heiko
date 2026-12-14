local t = require("heiko").test
local ui = require("ui")
local g = t.gen

local function draft(app)
	for _, item in ipairs(app:elements()) do
		if item.id == "composer-input" then return item.text end
	end
	error("missing composer")
end

local function inspect_commands(app)
	for _, event in ipairs(app:take_events()) do
		if type(event) == "table" then
			t.equal(event.NewRun, nil)
			t.equal(event.Say, nil)
		end
	end
end

local function consume(app, phone, command, token, keyboard)
	if phone then app:phone() else app:desktop() end
	app:open("new-run")
	app:click("composer-input")
	app:type(token)
	app:take_events()
	if keyboard then app:key("enter") else app:click("slash-" .. command) end
	inspect_commands(app)
	if command == "models" then
		app:assert_route("Models")
	else
		app:assert_route("NewRun")
		t.equal(draft(app), "")
		ui.click_button(app, "Inbox")
	end
	ui.click_button(app, "New run")
	app:assert_route("NewRun")
	t.equal(draft(app), "")
	-- A later host update reprojects workspace state into the editor.
	app:seed_run({ id = "other", title = "Other run", project = "heiko-agent" })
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

t.screen("inserting the goal command keeps it editable and shared", function(app)
	app:open("new-run")
	app:click("composer-input")
	app:type("/go")
	app:take_events()
	app:click("slash-goal")
	t.equal(draft(app), "/goal ")
	inspect_commands(app)
	ui.click_button(app, "Inbox")
	ui.click_button(app, "New run")
	t.equal(draft(app), "/goal ")
end)

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("slash_submission_target " .. mode .. " forwards one command with the exact prompt", function(app)
		app[mode](app)
		local target
		if mode == "desktop" then
			app:open("inbox")
			local in_list = false
			for _, element in ipairs(app:elements()) do
				if element.id == "client-list-inbox-waiting" then
					in_list = true
				elseif in_list and element.kind == "button" then
					app:assert_hittable(element.id)
					app:click(element.id)
					target = string.match(app:route(), 'item: Some%("inbox%-(.-)"%)')
					if target then break end
				end
			end
		else
			app:open("run")
			target = string.match(app:route(), '^Run%(RunId%("(.-)"%)%)$')
		end
		t.equal(type(target), "string")
		local prompt = "/plan  preserve café"
		app:click("composer-input")
		app:type(prompt)
		app:take_events()
		if mode == "desktop" then
			ui.click_button(app, "Send", 244)
		else
			app:key("enter")
		end
		local sends = {}
		for _, event in ipairs(app:take_events()) do
			t.equal(event.NewRun, nil)
			if event.Say then table.insert(sends, event.Say) end
		end
		t.equal(#sends, 1)
		t.equal(sends[1].run, target)
		t.equal(sends[1].text, prompt)
		t.equal(type(sends[1].request), "string")
		t.equal(#app:take_events(), 0)
	end)
end
