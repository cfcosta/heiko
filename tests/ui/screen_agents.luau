-- Agent pages and phone layout of agent settings and event logs.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

t.screen("Agents overview, creation, conversation, and home pages render", function(app)
	app:desktop()
	for _, name in ipairs({ "agents", "agent", "agent-new", "agents-home" }) do
		app:open(name)
		app:assert_layout_clean()
	end

	app:open("agent")
	app:assert_text("pr-triage")
	app:assert_layout_clean()
end)

t.screen("a setting's choices stay on one line on a phone", function(app)
	app:phone()
	app:open("agent-new")
	ui.click_button(app, "Model, limits and connections")
	app:assert_layout_clean()
	local models = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text ~= nil and string.find(el.text, "gpt-", 1, true) ~= nil then
			table.insert(models, el)
		end
	end
	t.equal(#models >= 4, true, "every model is a choice")

	local caps = {}
	for _, label in ipairs({ "250k", "500k", "1M", "2M", "5M" }) do
		for _, el in ipairs(app:elements()) do
			if el.kind == "button" and el.text ~= nil and (el.text == label or el.text == "✓ " .. label) then
				table.insert(caps, el)
				break
			end
		end
	end
	t.equal(#caps, 5, "every daily cap is a choice")
	for _, cap in ipairs(caps) do
		t.equal(cap.y, caps[1].y, cap.text .. " is on the first cap's line")
	end
end)

t.screen("an agent's events stay inside a phone", function(app)
	app:phone()
	app:open("agent")
	app:assert_layout_clean()
	t.equal(ui.has_text_substr(app, '"number":412'), false, "the event payload stays private")
	t.equal(ui.has_text_substr(app, "pulls:412"), false, "the delivery ID stays private")
	local visible = false
	for _, el in ipairs(app:elements()) do
		if el.kind == "text" and el.text and string.find(el.text, "Update · pulls", 1, true) then
			t.equal(el.x >= 0 and el.x + el.w <= 391, true, "the update fits inside the phone")
			visible = true
		end
	end
	t.equal(visible, true, "the event shows what woke the agent")
end)
