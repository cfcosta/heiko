local t = require("heiko").test

local function button(app, label)
	for _, element in app:elements() do
		if element.kind == "button" and element.text == label then
			return element.id
		end
	end
	return nil
end

local function press(app, label)
	local id = assert(button(app, label), "missing button " .. label)
	app:assert_hittable(id)
	app:click(id)
end

local function window(app, id)
	app:agent_form("window", { window = id })
end

local function seed_models(app)
	app:seed_catalog({
		projects = { { id = "heiko-agent", name = "Heiko" } },
		models = { { id = "gpt-6.2-sol" }, { id = "gpt-6-luna" } },
		default_model = "gpt-6-luna",
	})
end

local function open(app)
	app:agent_form("open")
	app:agent_form("catalog")
	local root = app:root()
	assert(root.kind == "luau" and root.owner.package == "heiko-default-root")
	assert(root.owner.contribution == "window" and #root.digest == 64)
	assert(not root.body_adapter, "New Agent rendered through the Rust page adapter")
	app:assert_visible("New agent")
end

local function focus(app, label)
	local field = app:agent_form("field", { label = label })
	app:assert_hittable(field)
	app:click(field)
end

local function type_into(app, label, value)
	focus(app, label)
	app:type(value)
end

local function review(app)
	app:assert_text("Starting it")
	assert(not button(app, "Start it"))
	local pending = app:agent_form("review")
	assert(#pending == 1 and pending[1].owner == "heiko-default-root")
	assert(pending[1].request.method == "create")
	assert(#app:agent_form("review") == 0, "the same press queued two operations")
	app:assert_visible("Confirm requested actions")
	return pending[1]
end

local function decide(app, pending, yes)
	local id = pending.request.id
	local control = (if yes then "effect-confirm-" else "effect-cancel-") .. id
	app:assert_hittable(control)
	app:click(control)
	local events = app:agent_form("decision")
	assert(#events == 1 and events[1].id == id and events[1].confirmed == yes)
	return id
end

local function model_catalog(app, count, slot, model, default_model)
	local choices = {}
	for index = 1, count do
		table.insert(choices, { id = if index == slot then model else "sample-" .. index })
	end
	app:seed_catalog({
		projects = { { id = "heiko-agent", name = "Heiko" } },
		models = choices,
		default_model = default_model,
	})
end

local function assert_model(app, model)
	local selected = {}
	for _, element in app:elements() do
		if element.kind == "button" and element.text and element.text:sub(1, #"✓ ") == "✓ "
			and element.text ~= "✓ 1M" and element.text ~= "✓ 30 s" then
			table.insert(selected, element.text)
		end
	end
	assert(#selected == 1 and selected[1] == "✓ " .. model, table.concat(selected, ", "))
end

t.screen("client_agent_form keeps the default beyond the picker window", function(app)
	for _, width in {390, 1440} do
		for _, overview in {false, true} do
			window(app, tostring(width) .. tostring(overview))
			app:resize(width, if width == 390 then 844 else 900)
			local model = if overview then string.rep("é", 51) else "gpt-6.2-sol"
			model_catalog(app, 50, 49, model, if overview then "sample-1" else model)
			open(app)
			if overview then
				app:agent_form("catalog", { default_model = model })
			end
			assert_model(app, model)
			type_into(app, "What it should do", "Check the release")
			press(app, "Start it")
			local pending = review(app)
			assert(pending.request.arguments.model == model, tostring(pending.request.arguments.model))
			decide(app, pending, false)
		end
	end
end)

t.screen("client_agent_form keeps an explicit model after moves, remounts and a live refresh", function(app)
	for _, width in {390, 1440} do
		window(app, tostring(width))
		app:resize(width, if width == 390 then 844 else 900)
		local model = "gpt-6.2-sol"
		model_catalog(app, 48, 2, model, "sample-1")
		open(app)
		press(app, model)
		assert_model(app, model)
		type_into(app, "What it should do", "Check the release")
		app:agent_form("leave")
		model_catalog(app, 64, 64, model, "sample-3")
		open(app)
		assert_model(app, model)
		model_catalog(app, 49, 49, model, "sample-4")
		assert_model(app, model)
		press(app, "Start it")
		local pending = review(app)
		assert(pending.request.arguments.model == model)
		decide(app, pending, false)
		model_catalog(app, 48, 0, model, "sample-5")
		assert_model(app, "sample-5")
		press(app, "Start it")
		pending = review(app)
		assert(pending.request.arguments.model == "sample-5")
		decide(app, pending, false)
	end
end)

t.screen("client_agent_form requests another choice for an unrepresentable default", function(app)
	window(app, "large-id")
	local model = string.rep("é", 257)
	model_catalog(app, 2, 2, model, model)
	open(app)
	type_into(app, "What it should do", "Check the release")
	app:assert_text("The selected model ID is too long for this picker.")
	assert(not button(app, "Start it"))
	focus(app, "Name")
	app:key("enter")
	assert(#app:agent_form("review") == 0)
	press(app, "sample-1")
	assert_model(app, "sample-1")
	press(app, "Start it")
	local pending = review(app)
	assert(pending.request.arguments.model == "sample-1")
	decide(app, pending, false)
end)

local function chat(app, name, repository, run)
	local project = "project-" .. repository
	app:agent_form("catalog", { agents = {
		{ name = name, repository = repository, project = project, chat = run },
	} })
	app:seed_run({ id = run, agent = name, title = "Agent conversation", project = project, repo = repository })
end

t.screen("client_agent_form offers the same review on click and Enter", function(app)
	for _, width in { 390, 1440 } do
		local clicked = nil
		for _, trigger in { "click", "enter" } do
			window(app, tostring(width) .. "-" .. trigger)
			app:resize(width, if width == 390 then 844 else 900)
			seed_models(app)
			open(app)
			type_into(app, "What it should do", "Check the release")
			app:key("enter")
			assert(#app:agent_form("review") == 0, "multiline Enter opened a review")
			app:type("every day")
			type_into(app, "Name", "release-check")
			press(app, "gpt-6.2-sol")
			press(app, "500k")
			press(app, "1 min")
			press(app, "files")
			if trigger == "click" then
				press(app, "Start it")
			else
				focus(app, "Name")
				app:key("enter")
				app:key("enter")
			end
			local pending = review(app)
			local args = pending.request.arguments
			assert(args.purpose == "Check the release\nevery day")
			if clicked then
				local expected = clicked.request.arguments
				assert(pending.owner == clicked.owner and pending.request.method == clicked.request.method)
				assert(args.name == expected.name and args.purpose == expected.purpose and args.model == expected.model)
				assert(args.daily_cap == expected.daily_cap and args.window_secs == expected.window_secs)
				assert(#args.servers == 1 and #expected.servers == 1 and args.servers[1] == expected.servers[1])
			else
				clicked = pending
			end
			app:key("enter")
			assert(#app:agent_form("review") == 0, "Enter during confirmation queued another request")
			decide(app, pending, false)
		end
	end
end)

t.screen("client_agent_form uses exact pending payloads and resolves either arrival order per window", function(app)
	window(app, "first")
	seed_models(app)
	open(app)
	type_into(app, "What it should do", "Check the release")
	app:key("enter")
	app:type("every day")
	app:assert_text("Left empty, it is named check-release-day.")
	type_into(app, "Name", "release-check")
	press(app, "gpt-6.2-sol")
	press(app, "500k")
	press(app, "1 min")
	press(app, "files")
	assert(not button(app, "disabled"))
	local active = assert(button(app, "Start it"))
	app:assert_hittable(active)
	focus(app, "Name")
	app:key("enter")
	app:key("enter")
	local first = review(app)
	local a = first.request.arguments
	assert(a.name == "release-check")
	assert(a.purpose == "Check the release\nevery day", tostring(a.purpose))
	assert(a.daily_cap == "500000" and a.window_secs == "60")
	assert(#a.servers == 1 and a.servers[1] == "files")
	assert(a.model == "gpt-6.2-sol")
	local first_id = decide(app, first, true)
	type_into(app, "What it should do", " later")

	window(app, "second")
	seed_models(app)
	open(app)
	type_into(app, "What it should do", "Track pull requests")
	press(app, "Start it")
	local second = review(app)
	local b = second.request.arguments
	assert(b.name == "track-pull-requests" and b.purpose == "Track pull requests")
	assert(b.daily_cap == "1000000" and b.window_secs == "30" and #b.servers == 0 and b.model == "gpt-6-luna")
	assert(second.window ~= first.window and second.request.id ~= first_id)
	local second_id = decide(app, second, true)
	assert(not app:agent_form("reply", { id = first_id, repository = "first-agent" }))
	chat(app, b.name, "second-agent", "second-run")
	assert(app:route():find("new-agent", 1, true), "chat alone navigated")
	assert(app:agent_form("reply", { id = second_id, repository = "second-agent" }))
	assert(app:route():find("second-run", 1, true))
	open(app)
	assert(not button(app, "Start it"), "submitted draft was retained after its conversation opened")

	window(app, "first")
	assert(app:agent_form("reply", { id = first_id, repository = "first-agent" }))
	app:assert_text("Waiting for its conversation")
	chat(app, a.name, "wrong-agent", "wrong-run")
	assert(app:route():find("new-agent", 1, true), "a different repository caused navigation")
	chat(app, a.name, "first-agent", "first-run")
	assert(app:route():find("first-run", 1, true))
	assert(not app:agent_form("reply", { id = first_id, repository = "first-agent" }))
	open(app)
	app:assert_text("later")
end)

t.screen("client_agent_form preserves drafts across rejection, departure and reconnection", function(app)
	window(app, "window")
	seed_models(app)
	open(app)
	type_into(app, "What it should do", "Index local notes")
	app:agent_form("disconnect")
	app:assert_text("Connect to the computer to start an agent")
	assert(not button(app, "Start it"))
	focus(app, "Name")
	app:key("enter")
	assert(#app:agent_form("review") == 0)

	app:agent_form("reconnect")
	press(app, "Start it")
	local first = review(app)
	decide(app, first, false)
	app:assert_text("The agent could not be started.")
	app:assert_text("Index local notes")
	press(app, "Try again")
	local second = review(app)
	local second_id = decide(app, second, true)
	assert(first.request.id ~= second_id and second.request.arguments.purpose == "Index local notes")
	app:agent_form("leave")
	app:agent_form("disconnect")
	app:agent_form("reconnect")
	assert(not app:agent_form("reply", { id = second_id, repository = "old-agent" }))
	assert(not app:route():find("old-agent", 1, true))
	open(app)
	app:assert_text("Index local notes")
	assert(not app:agent_form("reply", { id = second_id, repository = "old-agent" }))
	assert(#app:agent_form("review") == 0)

	chat(app, "index-local-notes", "existing-agent", "existing-run")
	app:assert_text("An agent has this name already.")
	assert(not button(app, "Start it"))
end)

local arrival_orders = {
	{"receipt", "catalog", "run"},
	{"catalog", "receipt", "run"},
	{"receipt", "run", "catalog"},
	{"run", "receipt", "catalog"},
	{"catalog", "run", "receipt"},
	{"run", "catalog", "receipt"},
}
for _, width in {390, 1440} do
	for _, arrival in arrival_orders do
		t.screen("client_agent_form opens the matching conversation with " .. table.concat(arrival, ", ")
			.. " at " .. width, function(app)
			window(app, "original")
			app:resize(width, if width == 390 then 844 else 900)
			seed_models(app)
			open(app)
			type_into(app, "What it should do", "Review new tickets")
			press(app, "Start it")
			local pending = review(app)
			local id = decide(app, pending, true)
			local repository, project, run = "target-repo", "target-project", "target-chat"
			local name = pending.request.arguments.name
			local function seed_run(run_id, run_repo, run_project)
				app:seed_run({ id = run_id, agent = name, title = "Agent conversation",
					project = run_project, repo = run_repo })
			end
			app:agent_form("catalog", { agents = {
				{ name = name, repository = "wrong-repo", project = project, chat = "wrong-repo-chat" },
				{ name = name, repository = "wrong-project-repo", project = "wrong-project", chat = "wrong-project-chat" },
			} })
			seed_run("wrong-repo-chat", "wrong-repo", project)
			seed_run("wrong-project-chat", repository, "wrong-project")
			seed_run("unrelated-chat", repository, project)
			seed_run(run, repository, "wrong-project")
			assert(app:route():find("new-agent", 1, true))
			type_into(app, "What it should do", " later")
			for index, event in arrival do
				if event == "receipt" then
					assert(app:agent_form("reply", { id = id, repository = repository }))
				elseif event == "catalog" then
					app:agent_form("catalog", { agents = {
						{ name = name, repository = repository, project = project, chat = run },
					} })
				else
					seed_run(run, repository, project)
				end
				local route = app:route()
				if index < 3 then
					assert(route:find("new-agent", 1, true), route)
				else
					assert(route:find(run, 1, true), route)
				end
			end
			assert(not app:agent_form("reply", { id = id, repository = repository }))
			assert(app:route():find(run, 1, true), "duplicate receipt changed the route")
			assert(#app:agent_form("review") == 0, "arrival scheduled another creation")
			open(app)
			app:assert_text("later")
		end)
	end
end

for _, width in {390, 1440} do
	for _, count in {255, 256, 257, 258} do
		t.screen("client_agent_form checks the exact name among " .. count .. " agents at " .. width, function(app)
			for _, scenario in {"first", "last", "absent"} do
				window(app, scenario)
				app:resize(width, if width == 390 then 844 else 900)
				seed_models(app)
				open(app)
				local needle = if scenario == "first" then "aaa-owner" else "zzz-owner"
				local suggested = width == 390 and scenario == "last"
				type_into(app, "What it should do", if suggested then "zzz owner" else "Review new tasks")
				if not suggested then
					type_into(app, "Name", needle)
				end
				assert(button(app, "Start it"), "new name unavailable before catalog refresh")

				local agents = {}
				for index = 1, count do
					local duplicate = scenario ~= "absent"
						and index == (if width == 390 then 1 else count)
					table.insert(agents, {
						name = if duplicate then needle else "review-" .. index,
						repository = "r-" .. index, project = "p-" .. index, chat = "run-" .. index,
					})
				end
				app:agent_form("catalog", { agents = agents })

				local start = button(app, "Start it")
				if width == 390 then
					focus(app, "Name")
					app:key("enter")
				elseif start then
					press(app, "Start it")
				end
				if scenario == "absent" then
					assert(start, "an available name lost its Start action")
					local pending = review(app)
					assert(pending.request.arguments.name == needle)
					decide(app, pending, false)
				else
					local pending = app:agent_form("review")
					assert(#pending == 0, pending[1] and pending[1].request.arguments.name)
					assert(not start, "an existing name still had a Start action")
					app:assert_text("An agent has this name already.")
					if suggested then
						app:assert_text("Left empty, it is named zzz-owner.")
					end
				end
			end
		end)
	end
end

local function server_inventory(app, servers)
	local empty = json.decode("[]")
	app:host_update({ Catalog = {
		agent = "coder", plugins = empty,
		projects = {{ id = "heiko-agent", name = "Heiko", repos = empty }},
		plugin_data = { ["heiko-mcp"] = { servers = servers } },
		repos = empty, open_projects = empty, closed_runs = empty,
		store = { path = "", size = "", sample_query = "" },
		pull_requests = false, checkout = "Unknown",
		models = { options = empty, settings = { hidden = empty }, agents = empty,
			access = { label = "", signed_in = false } },
	} })
end

local function assert_servers(pending, expected)
	local actual = pending.request.arguments.servers
	assert(#actual == #expected, "unexpected MCP server count " .. #actual)
	for i, server in expected do
		assert(actual[i] == server, "review used a different MCP server at " .. i)
	end
end

for _, width in {390, 1440} do
	for _, length in {64, 99, 100, 101, 127, 128} do
		t.screen("client_agent_form server_name_limit keeps " .. length .. " bytes at " .. width, function(app)
			window(app, tostring(width) .. "-" .. length)
			app:resize(width, if width == 390 then 844 else 900)
			seed_models(app)
			open(app)
			type_into(app, "What it should do", "Check service status")
			local name = string.rep("s", length)
			server_inventory(app, {{ name = name, enabled = true, command = "private-fixture" }})
			press(app, name)
			assert(button(app, "✓ " .. name))
			press(app, "Start it")
			local pending = review(app)
			assert_servers(pending, {name})
			assert(not string.find(json.encode(pending), "private-fixture", 1, true))
			decide(app, pending, false)
		end)
	end

	t.screen("client_agent_form server_name_limit keeps exact shared-prefix names at " .. width, function(app)
		window(app, "shared-prefix-" .. width)
		app:resize(width, if width == 390 then 844 else 900)
		seed_models(app)
		open(app)
		type_into(app, "What it should do", "Check service status")
		local prefix = string.rep("s", 100)
		local a, b = prefix .. string.rep("A", 28), prefix .. string.rep("_", 28)
		local rows = {{name = a, enabled = true}, {name = b, enabled = true}}
		local malformed = { "", "bad.name", "run/one", "a b", "é", string.rep("s", 129) }
		for n, name in malformed do
			table.insert(rows, {name = name, enabled = true})
		end
		table.insert(rows, {name = "disabled-long-name", enabled = false})
		server_inventory(app, rows)
		for _, name in malformed do assert(not button(app, name), "invalid name was selectable") end
		assert(not button(app, "disabled-long-name"))
		press(app, a)
		assert(button(app, "✓ " .. a) and button(app, b))
		press(app, b)
		assert(button(app, "✓ " .. a) and button(app, "✓ " .. b))
		app:agent_form("leave")
		app:agent_form("open")
		assert(button(app, "✓ " .. a) and button(app, "✓ " .. b))
		press(app, "✓ " .. a)
		focus(app, "Name")
		app:key("enter")
		local pending = review(app)
		assert_servers(pending, {b})
		decide(app, pending, false)
	end)
end

local function server_batch(slot, name, enabled)
	local result = {}
	for i = 1, slot - 1 do
		table.insert(result, {name = string.format("aaa-%02d", i), enabled = true})
	end
	table.insert(result, {name = name, enabled = enabled})
	return result
end

for _, width in {390, 1440} do
	for _, slot in {1, 31, 32, 33, 34, 64} do
		for _, mode in {"active", "saved", "removed", "disabled", "restored"} do
			t.screen("client_agent_form server_selection " .. mode .. " slot " .. slot .. " at " .. width, function(app)
				window(app, mode .. "-" .. slot .. "-" .. width)
				app:resize(width, if width == 390 then 844 else 900)
				seed_models(app)
				open(app)
				type_into(app, "What it should do", "Check service status")
				press(app, "files")
				assert(button(app, "✓ files"))
				if mode == "saved" then app:agent_form("leave") end
				server_inventory(app, server_batch(slot, if mode == "removed" then "other" else "files", mode ~= "disabled"))
				if mode == "saved" then app:agent_form("open") end
				if mode == "restored" then server_inventory(app, server_batch(1, "files", true)) end
				local show = mode ~= "removed" and mode ~= "disabled"
				assert((button(app, "✓ files") ~= nil) == show, "the full catalog lost the selected server")
				assert(app:root().owner.package == "heiko-default-root" and not app:root().body_adapter)
				press(app, "Start it")
				local pending = review(app)
				assert_servers(pending, if show then {"files"} else {})
				decide(app, pending, false)
			end)
		end
	end
end

t.screen("client_agent_form server_selection keeps 32 distinct submitted choices", function(app)
	window(app, "server-cap")
	app:resize(1440, 3300)
	seed_models(app)
	open(app)
	type_into(app, "What it should do", "Check service status")
	local expected = {}
	local inventory = {}
	for i = 1, 32 do
		local name = string.format("selected-%02d", i)
		table.insert(inventory, {name = name, enabled = true})
		table.insert(expected, name)
	end
	server_inventory(app, inventory)
	for _, name in expected do press(app, name) end
	local additions = server_batch(40, "available", true)
	for _, record in inventory do table.insert(additions, record) end
	table.insert(additions, {name = expected[1], enabled = true})
	server_inventory(app, additions)
	for _, name in expected do assert(button(app, "✓ " .. name)) end
	assert(not button(app, "aaa-01"), "a full selection can only remove a choice")
	press(app, "Start it")
	local pending = review(app)
	assert_servers(pending, expected)
	decide(app, pending, false)

	inventory[32].enabled = false
	server_inventory(app, additions)
	assert(not button(app, "✓ " .. expected[32]))
	press(app, "aaa-01")
	inventory[32].enabled = true
	server_inventory(app, additions)
	assert(not button(app, "✓ " .. expected[32]))
	table.remove(expected)
	table.insert(expected, 1, "aaa-01")
	press(app, "Start it")
	pending = review(app)
	assert_servers(pending, expected)
	decide(app, pending, true)
end)

for _, spec in {
	{390, {"add", "disable", "remount", "restore", "toggle", "remove", "reorder"}},
	{1440, {"reorder", "toggle", "add", "remove", "restore", "disable", "remount"}},
	{390, {"disable", "remove", "restore", "add", "toggle", "reorder", "remount"}},
	{1440, {"remount", "disable", "add", "restore", "reorder", "remove", "toggle"}},
} do
	local width, sequence = spec[1], spec[2]
	t.screen("client_agent_form server_selection compares reviewed intent after " .. table.concat(sequence, ", "), function(app)
		window(app, table.concat(sequence, "-"))
		app:resize(width, if width == 390 then 844 else 900)
		seed_models(app)
		open(app)
		type_into(app, "What it should do", "Check service status")
		press(app, "files")
		local explicit = true
		local available = true
		local catalog = server_batch(1, "files", true)
		for index, event in sequence do
			if event == "add" or event == "reorder" then
				catalog = server_batch(36 + index, if available then "files" else "other", true)
			elseif event == "disable" or event == "remove" then
				available = false
				catalog = server_batch(3, if event == "disable" then "files" else "other", event == "remove")
			elseif event == "restore" then
				available = true
				catalog = server_batch(40, "files", true)
			elseif event == "remount" then
				app:agent_form("leave")
				app:agent_form("open")
			elseif event == "toggle" and available then
				-- Keep the unmarked choice in the picker when selecting it again.
				if not explicit then catalog = server_batch(1, "files", true) end
				server_inventory(app, catalog)
				press(app, if explicit then "✓ files" else "files")
				explicit = not explicit
			end
			server_inventory(app, catalog)
			local exact = available and explicit
			assert((button(app, "✓ files") ~= nil) == exact)
			press(app, if button(app, "Try again") then "Try again" else "Start it")
			local pending = review(app)
			assert_servers(pending, if exact then {"files"} else {})
			decide(app, pending, index == #sequence)
		end
	end)
end
