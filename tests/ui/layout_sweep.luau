-- Layout invariant sweep across every demo screen on desktop and phone.
local heiko = require("heiko")
local t = heiko.test

t.screen("every demo screen renders without zero-size or horizontal overflow", function(app)
	local screens = app.screens()
	t.equal(#screens > 20, true, "demo exposes its full screen list")

	local failures = {}
	-- The desktop, the phone, and the phone as `--phone` draws it inside
	-- a desktop's window, where what the window places (a modal) has to
	-- land on the phone.
	local sizes = {
		{ name = "1440x900", set = function()
			app:resize(1440, 900)
		end },
		{ name = "390x844", set = function()
			app:resize(390, 844)
		end },
		{ name = "phone preview", set = function()
			app:preview()
		end },
	}
	for _, size in ipairs(sizes) do
		size.set()
		for _, screen in ipairs(screens) do
			app:open(screen)
			local ok, err = pcall(function()
				app:assert_layout_clean()
			end)
			if not ok then
				table.insert(failures, screen .. " (" .. size.name .. "): " .. tostring(err))
			end
		end
	end
	if #failures > 0 then
		error(table.concat(failures, "\n\n"))
	end
end)
