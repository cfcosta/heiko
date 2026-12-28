local t = require("heiko").test

for _, mode in ipairs({ "desktop", "phone" }) do
	for screen, plugin in pairs({
		["plugins-compaction"] = "heiko-compaction",
		["plugins-memory"] = "heiko-memory",
	}) do
		t.screen(mode .. " observes the settings fetch for " .. screen, function(app)
			app[mode](app)
			app:open(screen)
			app:assert_text("Drawing…")
			local seen = app:events()
			t.equal(app:events(), seen)
			t.equal(app:take_events(), seen)
			t.equal(#app:take_events(), 0)
			t.equal(#seen, 1)
			local fetch = seen[1].PluginFetch
			t.equal(fetch.plugin, "heiko-luau-plugins")
			t.equal(fetch.query.view, "settings")
			t.equal(fetch.query.plugin, plugin)
			app:host_update({ PluginFetched = {
				plugin = fetch.plugin, key = fetch.key,
				reply = { Ok = { tree = "plan", root = { piece = "text", text = "matched settings result" } } },
			} })
			app:assert_text("matched settings result")
		end)
	end
end


t.screen_property("fetch observations model render, drain, errors and cache across resize", function(draw, app)
	app:open("plugins-compaction")
	local fetch = app:events()[1].PluginFetch
	local queued = app:events()
	local result = "Drawing…"
	local operations = draw(t.gen.lists(t.gen.sampled_from({ "peek", "drain", "resize", "wrong key", "success", "error" }), { min = 1, max = 10 }))
	for _, op in ipairs(operations) do
		if op == "drain" then
			t.equal(app:take_events(), queued)
			queued = json.decode("[]")
		elseif op == "resize" then
			if draw(t.gen.booleans()) then app:phone() else app:desktop() end
		elseif op == "wrong key" or op == "success" or op == "error" then
			local key = if op == "wrong key" then fetch.key .. "$unrelated" else fetch.key
			local reply = if op == "error" then { Err = "read failed" } else { Ok = { tree = "plan", root = { piece = "text", text = "settings rendered" } } }
			app:host_update({ PluginFetched = { plugin = fetch.plugin, key = key, reply = reply } })
			if result == "Drawing…" then
				if op == "success" then result = "settings rendered" end
				if op == "error" then result = "read failed" end
			end
		end
		t.equal(app:events(), queued)
		app:assert_text(result)
	end
end, { cases = 12 })
