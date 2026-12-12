local t = require("heiko").test

local function click(app, id)
	app:assert_hittable(id)
	app:click(id)
end

local function search(app, query)
	click(app, "btn-search")
	app:type(query)
	app:key("enter")
end

local function read(app, id)
	for _, el in ipairs(app:elements()) do
		if el.id == id then return el.text end
	end
	error("missing " .. id)
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("#155 a rejected issue edit remains recoverable on " .. mode, function(app)
		app[mode](app)
		app:open("issue")
		click(app, "issue-edit")
		click(app, "issue-edit-title")
		app:type("ADDED")
		local title = read(app, "issue-edit-title")
		t.equal(title:find("ADDED", 1, true) ~= nil, true)
		app:take_events()
		click(app, "issue-edit-save")
		local actions = {}
		for _, event in ipairs(app:take_events()) do
			if event.PluginAct then table.insert(actions, event.PluginAct) end
		end
		t.equal(#actions, 1)
		local save = actions[1]
		t.equal(save.action.args.title, title)
		t.equal(save.action.args.issue, "is-3f2a")
		t.equal(type(save.request), "string")
		t.equal(pcall(function() app:assert_hittable("issue-edit-save") end), false)
		app:open("issues-board")
		app:host_update({ PluginActionFinished = { plugin = save.plugin, request = save.request, error = "offline" } })
		app:open("issue")
		t.equal(read(app, "issue-edit-title"), title)
		app:assert_text("offline")
		app:take_events()
		click(app, "issue-edit-save")
		local retry = app:take_events()[1].PluginAct
		t.equal(retry.action, save.action)
		t.equal(retry.request == save.request, false)
		app:host_update({ PluginActionFinished = { plugin = save.plugin, request = save.request } })
		t.equal(read(app, "issue-edit-title"), title)
		click(app, "issue-edit-title")
		app:type("MORE")
		local newer = read(app, "issue-edit-title")
		app:host_update({ PluginActionFinished = { plugin = save.plugin, request = retry.request } })
		t.equal(read(app, "issue-edit-title"), newer)
		click(app, "issue-edit-cancel")
		click(app, "issue-edit")
		t.equal(read(app, "issue-edit-title") == newer, false)
	end)

	for _, path in ipairs({ "active", "alert", "switch", "control" }) do
		t.screen("#156 one pending stop via " .. path .. " on " .. mode, function(app)
			app[mode](app)
			app:open(path == "active" and "active" or "run")
			local stop = path == "active" and "active-stop-retry-after" or "run-stop-btn"
			app:take_events()
			click(app, stop)
			t.equal(app:take_events(), { { Cancel = { run = "retry-after" } } })
			if path == "alert" then
				app:host_update({ Alert = { title = "Could not refresh models", message = "offline" } })
			elseif path == "switch" then
				search(app, "active work")
				app:assert_route("Active")
				stop = "active-stop-retry-after"
			end
			if pcall(function() app:assert_hittable(stop) end) then app:click(stop) end
			for _, e in ipairs(app:take_events()) do
				if e.Cancel then error("duplicate stop for " .. e.Cancel.run) end
			end
		end)
	end

	for _, cross in ipairs({ false, true }) do
		t.screen("#157 one failed steer across " .. (cross and "two runs " or "one run ") .. mode, function(app)
			app[mode](app)
			app:open("run")
			local function send(run, text)
				app:take_events()
				click(app, "composer-input")
				app:type(text)
				click(app, "composer-submit")
				local sent = {}
				for _, e in ipairs(app:take_events()) do
					if e.Say then table.insert(sent, e.Say) end
				end
				t.equal(#sent, 1)
				t.equal(sent[1].run, run)
				t.equal(sent[1].text, text)
				t.equal(type(sent[1].request), "string")
				return sent[1]
			end
			local function failed()
				local n = 0
				for _, el in ipairs(app:elements()) do
					if el.id:match("^steer%-recover%-") then n += 1 end
				end
				return n
			end
			local first = send("retry-after", "identical")
			if cross then search(app, "pdf-ingest") end
			local second = send(cross and "pdf-ingest" or "retry-after", "identical")
			t.equal(first.request == second.request, false)
			t.equal(failed(), 0)
			app:host_update({ Steered = { run = second.run, text = second.text, request = "peer" } })
			app:host_update({ SayFinished = { run = first.run, request = first.request, error = "denied" } })
			t.equal(failed(), cross and 0 or 1)
			app:host_update({ Steered = { run = second.run, text = second.text, request = second.request } })
			if cross then search(app, "retry-after") end
			t.equal(failed(), 1)
			app:assert_text("denied")
			click(app, "composer-input")
			app:type("newer")
			local restore
			for _, el in ipairs(app:elements()) do
				if el.id:match("^steer%-recover%-") then restore = el.id end
			end
			click(app, restore)
			t.equal(failed(), 0)
			app:take_events()
			click(app, "composer-submit")
			for _, event in ipairs(app:take_events()) do
				if event.Say then
					t.equal(event.Say.run, first.run)
					t.equal(event.Say.text, "newer\nidentical")
					return
				end
			end
			error("no recovered Say")
		end)
	end
end
