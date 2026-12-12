-- Contract checks for the screen harness itself.
local heiko = require("heiko")
local t = heiko.test

t.screen("offscreen controls are present but neither visible nor hittable", function(app)
	app:resize(390, 240)
	local children = {}
	for i = 1, 40 do
		table.insert(children, { piece = "button", label = "Probe " .. i, action = "probe" })
	end
	app:render_tree({ piece = "stack", children = children })
	app:assert_hittable("Probe 1")
	app:assert_present("Probe 40")
	local visible, error_text = pcall(function()
		app:assert_visible("Probe 40")
	end)
	t.equal(visible, false, "offscreen control is not visible")
	t.equal(string.find(tostring(error_text), "clipped or outside the viewport", 1, true) ~= nil, true, "visibility failure identifies clipping")
	local hittable = pcall(function()
		app:assert_hittable("Probe 40")
	end)
	t.equal(hittable, false, "offscreen control cannot receive a click")
end)

t.screen("reset discards unanswered launches between generated cases", function(app)
	app:open("new-run")
	app:click("composer-input")
	app:type("left pending")
	app:take_events()
	app:click("composer-submit")
	local launches = {}
	for _, event in ipairs(app:take_events()) do
		if event.NewRun then table.insert(launches, event.NewRun) end
	end
	t.equal(#launches, 1)
	local request = launches[1].request
	app:assert_visible("launch-state-" .. request)

	app:reset()
	app:open("new-run")
	for _, element in ipairs(app:elements()) do
		t.equal(element.id ~= "launch-state-" .. request, true, "previous case still pending")
	end
end)
