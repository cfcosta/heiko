-- A phone shows one half of a tab at a time and lists its tabs in the menu
-- (ADR 0093).
local t = require("heiko").test
local ui = require("ui")

local function ids(app, prefix)
	local found = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.find(el.text or "", prefix, 1, true) == 1 then
			table.insert(found, el)
		end
	end
	return found
end

t.screen("phone_halves an app and its chat take turns", function(app)
	app:phone()
	app:open("app")
	ui.assert_default_root(app)
	app:assert_text("8 customers")
	-- Without its chat an app keeps one line to ask in.
	app:assert_visible("app-message")
	t.equal(ui.has_text(app, "sales answers"), false)
	ui.assert_button_absent(app, "App and chat")
	ui.click_button(app, "Chat only")
	app:assert_text("sales answers")
	t.equal(ui.has_text(app, "8 customers"), false)
	app:assert_layout_clean()
	ui.click_button(app, "App only")
	app:assert_text("8 customers")
	app:assert_layout_clean()
end)

t.screen("phone_halves the menu lists every open thing once", function(app)
	app:phone()
	app:open("app")
	local on_page = #ids(app, "Customers")
	ui.click_button(app, "More")
	app:assert_visible("Navigation menu")
	local tabs = ids(app, "Close ")
	assert(#tabs > 1, "the menu has the tabs")
	t.equal(#ids(app, "Customers"), on_page + 1)
	app:assert_layout_clean()
	ui.click_button(app, "Close Customers")
	t.equal(ui.find_button(app, "Close Customers"), nil)
end)

t.screen("phone_halves a long table and its cells fit a phone", function(app)
	app:phone()
	for _, screen in ipairs({ "skills", "memory", "memory-note", "plugins-memory" }) do
		app:open(screen)
		app:assert_layout_clean()
		for _, el in ipairs(app:elements()) do
			local letters = #(el.text or "")
			if el.kind == "text" and letters > 4 then
				assert(el.w > 14, screen .. " breaks " .. el.text .. " into a column of letters")
			end
		end
	end
end)
