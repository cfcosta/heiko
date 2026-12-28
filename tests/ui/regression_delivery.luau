local t = require("heiko").test
local ui = require("ui")

local click = ui.click

local function search(app, query)
	ui.click_button(app, "Search")
	app:type(query)
	app:key("enter")
end

local function find_title_input(app, min_x)
	local elements = app:elements()
	local saw_label = false
	for _, el in ipairs(elements) do
		if (min_x == nil or el.x >= min_x) then
			if el.text == "Title" then
				saw_label = true
			elseif saw_label and el.kind == "textbox" then
				return el
			end
		end
	end
	for _, el in ipairs(elements) do
		if el.id == "issue-edit-title" then
			return el
		end
	end
	error("missing title input")
end

local function find_active_stop(app, run_title, min_x)
	local elements = app:elements()
	local row_idx = nil
	for i, el in ipairs(elements) do
		if el.kind == "button" and el.text == run_title and (min_x == nil or el.x >= min_x) then
			row_idx = i
			break
		end
	end
	if row_idx == nil then return nil end
	for i = row_idx + 1, #elements do
		local el = elements[i]
		if el.kind == "button" and (min_x == nil or el.x >= min_x) then
			if el.text == "Stop" then
				return el
			end
			return nil
		end
	end
	return nil
end

for _, mode in ipairs({ "desktop", "phone" }) do
	local min_x = mode == "desktop" and 244 or nil

	for _, path in ipairs({ "active", "alert", "switch", "control" }) do
		t.screen("#156 one pending stop via " .. path .. " on " .. mode, function(app)
			app[mode](app)
			app:open(path == "active" and "active" or "run")
			local function find_stop(on_active)
				if on_active then
					return find_active_stop(app, "retry-after", min_x)
				end
				return ui.find_button(app, if mode == "phone" then "Cancel" else "Cancel the run", min_x)
			end
			local on_active = path == "active"
			app:take_events()
			local btn = assert(find_stop(on_active), "missing stop button")
			click(app, btn.id)
			t.equal(app:take_events(), { { Cancel = { run = "retry-after" } } })
			if path == "alert" then
				app:host_update({ Alert = { title = "Could not refresh models", message = "offline" } })
			elseif path == "switch" then
				search(app, "active work")
				app:assert_route("Active")
				on_active = true
			end
			local again = find_stop(on_active)
			if again and pcall(function() app:assert_hittable(again.id) end) then app:click(again.id) end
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
					if el.kind == "button" and el.text == "Restore to composer" then n += 1 end
				end
				return n
			end
			local first = send("retry-after", "identical")
			if cross then search(app, "pdf-ingest") end
			local second = send(cross and "pdf-ingest" or "retry-after", "identical")
			t.equal(first.request == second.request, false)
			t.equal(failed(), 0)
			app:host_update({ Steered = { run = second.run, text = second.text, request = "00000000-0000-0000-0000-000000000157" } })
			app:host_update({ SayFinished = { run = first.run, request = first.request, error = "denied" } })
			t.equal(failed(), cross and 0 or 1)
			app:host_update({ Steered = { run = second.run, text = second.text, request = second.request } })
			if cross then search(app, "retry-after") end
			t.equal(failed(), 1)
			app:assert_text("denied")
			click(app, "composer-input")
			app:type("newer")
			ui.click_button(app, "Restore to composer", min_x)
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
