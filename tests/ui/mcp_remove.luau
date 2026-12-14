local t = require("heiko").test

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

local function find_button(app, label)
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == label then return el end
	end
	return nil
end

local function click_btn(app, label)
	local btn = find_button(app, label)
	assert(btn ~= nil, "missing button " .. label)
	app:assert_hittable(btn.id)
	app:click(btn.id)
end

local function assert_btn_hittable(app, label)
	local btn = find_button(app, label)
	assert(btn ~= nil, "missing button " .. label)
	app:assert_hittable(btn.id)
end

local function assert_btn_absent(app, label)
	t.equal(find_button(app, label), nil, "expected button to be absent: " .. label)
end

for _, mode in ipairs({ "desktop", "phone" }) do
	for _, step in ipairs({ "cancel", "resize" }) do
		t.screen("#163 MCP removal after " .. step .. " on " .. mode, function(app)
			app[mode](app)
			app:open("client-mcp-global")
			app:take_events()
			click_btn(app, "Remove")
			t.equal(#remove_events(app), 0)
			assert_btn_hittable(app, "Remove it")
			if step == "cancel" then
				click_btn(app, "Cancel removal")
				assert_btn_absent(app, "Remove it")
				click_btn(app, "Remove")
				t.equal(#remove_events(app), 0)
			else
				if mode == "phone" then app:desktop() else app:phone() end
			end
			click_btn(app, "Remove it")
			local removals = remove_events(app)
			t.equal(#removals, 1)
			t.equal(removals[1].name, "shared-name")
			t.equal(#removals[1].expected, 64)
			click_btn(app, "Remove")
			t.equal(#remove_events(app), 0)
		end)
	end
end

t.screen("#163 shared UI cannot authorize removal", function(app)
	app:desktop()
	app:open("client-mcp-global")
	app:take_events()
	for _, key in ipairs({ "removing", "removing.global", "client-mcp-actions-removing.global" }) do
		app:host_update({ Ui = { plugin = "heiko-mcp", key = key, value = "shared-name" } })
	end
	assert_btn_absent(app, "Remove it")
	click_btn(app, "Remove")
	t.equal(#remove_events(app), 0)
	click_btn(app, "Remove it")
	t.equal(#remove_events(app), 1)
end)
