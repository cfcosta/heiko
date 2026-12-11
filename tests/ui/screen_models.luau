-- Model settings, provider labels, and default model selection.
local heiko = require("heiko")
local t = heiko.test

t.screen("Models shows provider and model labels", function(app)
	app:desktop()
	app:open("models")
	app:assert_layout_clean()
	app:assert_text("Models")
	app:assert_text("gpt-")
end)

t.screen("models screen activates a model and emits SetDefaultModel", function(app)
	app:desktop()
	app:open("models")
	app:assert_layout_clean()

	local target = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 6) == "model-" then
			target = el
		end
	end
	t.equal(target ~= nil, true, "models screen lists clickable models")

	app:take_events()
	app:click(target.id)
	local events = app:take_events()
	local changed = false
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.SetDefaultModel ~= nil then
			changed = true
		end
	end
	t.equal(changed, true, "clicking a model on Models screen emits SetDefaultModel")
	app:assert_layout_clean()
end)
