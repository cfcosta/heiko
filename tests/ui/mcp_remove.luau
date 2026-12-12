local t = require("heiko").test

local function click(app, id)
	app:assert_hittable(id)
	app:click(id)
end

local function remove_events(app)
	local removals = {}
	for _, event in ipairs(app:take_events()) do
		local send = event.PluginAct
		if send and send.plugin == "heiko-mcp" and send.action.act == "remove" then
			table.insert(removals, send.action)
		end
		t.equal(event.Ui ~= nil and event.Ui.event.key == "removing", false)
	end
	return removals
end

for _, mode in ipairs({ "desktop", "phone" }) do
	for _, step in ipairs({ "return", "escape", "edit", "cancel", "resize" }) do
		t.screen("#163 MCP removal after " .. step .. " on " .. mode, function(app)
			app[mode](app)
			app:open("mcp")
			app:take_events()
			local button
			for _, el in ipairs(app:elements()) do
				if el.text == "Remove" and pcall(function() app:assert_hittable(el.id) end) then
					button = el.id
					break
				end
			end
			t.equal(type(button), "string")
			click(app, button)
			t.equal(#remove_events(app), 0)
			app:assert_hittable("Remove it")
			if step == "return" then
				click(app, mode == "phone" and "tab-inbox" or "nav-inbox")
				click(app, "btn-search")
				app:type("mcp")
				app:key("enter")
				app:assert_text("MCP servers")
			elseif step == "escape" then
				app:key("escape")
			elseif step == "cancel" then
				click(app, "Cancel removal")
			elseif step == "resize" then
				if mode == "phone" then app:desktop() else app:phone() end
			else
				click(app, "Edit")
				for _, el in ipairs(app:elements()) do
					if el.id:find("plugin-input-heiko-mcp-mcp-entry.", 1, true) == 1 then
						click(app, el.id)
						for _ = 1, #el.text do app:key("right") end
						for _ = 1, #el.text do app:key("backspace") end
						app:type('{"url":"https://example.invalid/git"}')
						break
					end
				end
				app:take_events()
				click(app, "Save")
				local save = app:take_events()[1].PluginAct
				t.equal(save.action.name, "git")
				t.equal(save.action.entry.url, "https://example.invalid/git")
				app:host_update({ PluginActionFinished = { plugin = save.plugin, request = save.request } })
			end
			if step ~= "resize" then
				t.equal(pcall(function() app:assert_hittable("Remove it") end), false)
				click(app, button)
				t.equal(#remove_events(app), 0)
			end
			click(app, "Remove it")
			local removals = remove_events(app)
			t.equal(#removals, 1)
			t.equal(removals[1].name, "git")
			t.equal(#removals[1].expected, 64)
			click(app, "Remove")
			t.equal(#remove_events(app), 0)
		end)
	end
end

t.screen("#163 shared UI cannot authorize removal", function(app)
	app:desktop()
	app:open("mcp")
	app:take_events()
	for _, key in ipairs({ "removing", "removing.project.heiko-agent" }) do
		app:host_update({ Ui = { plugin = "heiko-mcp", key = key, value = "git" } })
	end
	click(app, "Remove")
	t.equal(#remove_events(app), 0)
	click(app, "Remove it")
	t.equal(#remove_events(app), 1)
end)
