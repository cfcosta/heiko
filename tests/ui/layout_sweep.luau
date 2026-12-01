-- Layout invariant sweep across every demo screen on desktop and phone.
local heiko = require("heiko")
local t = heiko.test

t.screen("every demo screen renders without zero-size or horizontal overflow", function(app)
	local screens = app.screens()
	t.equal(#screens > 20, true, "demo exposes its full screen list")

	local failures = {}
	for _, viewport in ipairs({ { 1440, 900 }, { 390, 844 } }) do
		app:resize(viewport[1], viewport[2])
		for _, screen in ipairs(screens) do
			app:open(screen)
			local ok, err = pcall(function()
				app:assert_layout_clean()
			end)
			if not ok then
				table.insert(failures, screen .. " (" .. viewport[1] .. "x" .. viewport[2] .. "): " .. tostring(err))
			end
		end
	end
	if #failures > 0 then
		error(table.concat(failures, "\n\n"))
	end
end)
