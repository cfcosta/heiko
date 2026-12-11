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
