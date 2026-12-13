local t = require("heiko").test

local function open(app)
	app:open("client-search")
	local root = app:root()
	t.equal(root.kind, "luau")
	t.equal(root.owner.package, "heiko-default-root")
	t.equal(root.owner.contribution, "window")
	t.equal(#root.digest, 64)
end

local function search(app, width)
	app:resize(width or 390, 844)
	local hit
	for _, element in app:elements() do
		if element.text == "Search" and element.kind == "button" then
			hit = element.id
		end
	end
	app:click(assert(hit, "missing phone Search action"))
	app:assert_visible("search-input")
	app:assert_visible("search-palette-dialog")
end

local function visible_button(app, label)
	local hits = {}
	local errors = {}
	for _, element in app:elements() do
		if element.kind == "button" and element.text == label then
			local ok, error = pcall(function() app:assert_hittable(element.id) end)
			if ok then table.insert(hits, element.id) else table.insert(errors, tostring(error)) end
		end
	end
	t.equal(#hits, 1, label .. " " .. table.concat(errors, ", "))
	return hits[1]
end

t.screen("client_search keeps a result by identity when paging, resizing and editing", function(app)
	app:seed_catalog({ projects = { { id = "palette", name = "Palette" } } })
	for i = 1, 27 do
		app:seed_run({ id = "palette-" .. i, title = "Palette match " .. i, project = "palette" })
	end
	open(app)
	search(app)
	app:take_events()
	app:type("palette match")
	for _ = 1, 26 do app:key("down") end
	local selected = visible_button(app, "Palette match 1")
	app:resize(1440, 540)
	t.equal(visible_button(app, "Palette match 1"), selected)
	app:resize(390, 540)
	t.equal(visible_button(app, "Palette match 1"), selected)
	app:type(" nonexistent")
	app:assert_text('No matches for "palette match nonexistent"')
	app:key("enter")
	t.equal(app:route(), "Inbox { done: false, item: None }")
	for _ = 1, #" nonexistent" do app:key("backspace") end
	app:assert_hittable(visible_button(app, "Palette match 27"))
	app:key("enter")
	t.equal(app:route(), 'Run(RunId("palette-27"))')
	t.equal(#app:take_events(), 0)
end)

t.screen("client_search opens the exact repository action and excludes first-run setup", function(app)
	app:seed_catalog({
		projects = { { id = "palette", name = "Palette", repos = { "same-prefix-one", "same-prefix-two" } } },
	})
	open(app)
	search(app)
	app:type("setup")
	app:assert_text('No matches for "setup"')
	app:key("enter")
	t.equal(app:route(), "Inbox { done: false, item: None }")
	app:key("escape")

	search(app)
	app:take_events()
	app:type("same-prefix-two")
	app:click(visible_button(app, "same-prefix-two"))
	app:assert_route("Repositories")
	app:assert_hittable("repo-remove-same-prefix-two")
	t.equal(#app:take_events(), 0)
end)

t.screen("client_search opens the project plugin route with its full parameters", function(app)
	open(app)
	-- The registry-free fixture has no project-installed Memory page.
	if app:root().platform == "phone" then
		search(app)
		app:type("history")
		app:key("enter")
		t.equal(app:route(), "History")
		return
	end
	search(app, 1440)
	app:type("memory")
	app:assert_hittable(visible_button(app, "Memory"))
	app:take_events()
	app:key("enter")
	local destination = app:route()
	t.equal(destination, 'Plugin { plugin: "heiko-luau-plugins", page: "luau-plugins", params: {"entry": "heiko-memory", "page": "notes", "project": "heiko-agent"} }')
	local events = app:take_events()
	t.equal(#events, 1)
	local fetch = assert(events[1].PluginFetch)
	t.equal(fetch.plugin, "heiko-luau-plugins")
	t.equal(fetch.action, {
		act = "page", decide = false, drafts = {}, page = "notes", plugin = "heiko-memory",
		params = { entry = "heiko-memory", page = "notes", project = "heiko-agent" },
	})
end)
