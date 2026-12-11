-- Agent pages and phone layout of agent settings and event logs.
local heiko = require("heiko")
local t = heiko.test

-- The probed elements of `kind` whose text starts with `prefix`.
local function probed(app, kind, prefix)
	local found = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == kind and string.sub(el.text, 1, #prefix) == prefix then
			table.insert(found, el)
		end
	end
	return found
end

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
	app:assert_layout_clean()
	local models = probed(app, "segment", "gpt-")
	t.equal(#models >= 4, true, "every model is a choice")
	for _, model in ipairs(models) do
		t.equal(model.y, models[1].y, model.text .. " is on the first model's line")
	end
end)

t.screen("an agent's events stay inside a phone", function(app)
	app:phone()
	app:open("agent")
	app:assert_layout_clean()
	local data = probed(app, "mono", '{"number":412')
	t.equal(#data, 1, "the first event's data is drawn")
	t.equal(data[1].x + data[1].w <= 391, true, "it wraps inside the phone")
end)
