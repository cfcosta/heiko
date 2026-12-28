local t = require("heiko").test
local ui = require("ui")
local click_btn = ui.click_button
local assert_btn_hittable = ui.assert_button_hittable
local assert_btn_absent = ui.assert_button_absent

local function remove_events(app)
	local removals = {}
	for _, event in ipairs(app:take_events()) do
		local send = event.PluginAct
		if send and send.plugin == "heiko-mcp" and send.action.act == "remove" then
			table.insert(removals, send.action)
		end
		t.equal(event.Ui ~= nil and event.Ui.event.key == "editor", false)
	end
	return removals
end

for _, mode in ipairs({ "desktop", "phone" }) do
	for _, step in ipairs({ "cancel", "resize" }) do
		t.screen("#163 MCP removal after " .. step .. " on " .. mode, function(app)
			app[mode](app)
			app:open("mcp")
			app:take_events()
			click_btn(app, "Remove")
			t.equal(#remove_events(app), 0)
			assert_btn_hittable(app, "Confirm removal")
			if step == "cancel" then
				click_btn(app, "Cancel")
				assert_btn_absent(app, "Confirm removal")
				click_btn(app, "Remove")
				t.equal(#remove_events(app), 0)
			else
				if mode == "phone" then app:desktop() else app:phone() end
			end
			click_btn(app, "Confirm removal")
			local removals = remove_events(app)
			t.equal(#removals, 1)
			t.equal(removals[1].name, "git")
			t.equal(#removals[1].expected, 64)
			click_btn(app, "Remove")
			t.equal(#remove_events(app), 0)
		end)
	end
end

t.screen("#163 shared UI cannot authorize removal", function(app)
	app:desktop()
	app:open("mcp")
	app:take_events()
	app:host_update({ Ui = {
		plugin = "heiko-mcp", key = "editor",
		value = { Removing = { name = "git", expected = string.rep("0",64), token = "remote" } },
	} })
	assert_btn_absent(app, "Confirm removal")
	click_btn(app, "Remove")
	t.equal(#remove_events(app), 0)
	click_btn(app, "Confirm removal")
	t.equal(#remove_events(app), 1)
end)
