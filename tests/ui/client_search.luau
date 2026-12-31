local fixtures = require("fixtures")
local t = require("heiko").test

local function open(app)
	app:open("client-search")
	require("ui").assert_default_root(app)
end

local function visible_button(app, label)
	local hits = {}
	local errors = {}
	for _, element in app:elements() do
		if element.kind == "button" and element.text == label then
			local ok, failure = pcall(function() app:assert_hittable(element.id) end)
			if ok then table.insert(hits, element.id) else table.insert(errors, tostring(failure)) end
		end
	end
	t.equal(#hits, 1, label .. " " .. table.concat(errors, ", "))
	return hits[1]
end

local function search(app, width)
	app:resize(width or 390, 844)
	app:click(visible_button(app, "Search"))
	app:assert_visible("search-input")
	app:assert_visible("search-palette-dialog")
end

t.screen("client_search keeps a result by identity when paging, resizing and editing", function(app)
	app:seed_catalog({ owners = fixtures.owners({ { id = "agent-0199b283-f06a-722b-8c75-476700ee1000", name = "Palette" } }) })
	for i = 1, 27 do
		app:seed_run({ id = "palette-" .. i, title = "Palette match " .. i, owner = "agent-0199b283-f06a-722b-8c75-476700ee1000" })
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
	t.equal(app:route(), "Issues { view: Board, column: None, filters: {} }")
	for _ = 1, #" nonexistent" do app:key("backspace") end
	app:assert_hittable(visible_button(app, "Palette match 27"))
	app:key("enter")
	t.equal(app:route(), 'Run(RunId("palette-27"))')
	t.equal(#require("ui").asked(app), 0)
end)

t.screen("client_search opens the exact repository action and excludes first-run setup", function(app)
	app:seed_catalog({
		owners = fixtures.owners({ { id = "agent-0199b283-f06a-722b-8c75-476700ee1000", name = "Palette" } }),
		repos = { { name = "same-prefix-one" }, { name = "same-prefix-two" } },
	})
	open(app)
	search(app)
	app:type("setup")
	app:assert_text('No matches for "setup"')
	app:key("enter")
	t.equal(app:route(), "Issues { view: Board, column: None, filters: {} }")
	app:key("escape")

	search(app)
	app:take_events()
	app:type("same-prefix-two")
	app:click(visible_button(app, "same-prefix-two"))
	app:assert_route("Repositories")
	app:assert_text("same-prefix-two")
	app:assert_hittable("Remove")
	t.equal(#app:take_events(), 0)
end)

t.screen("client_search opens the owner page without sending route fields as parameters", function(app)
	open(app)
	-- The registry-free fixture has no workspace-installed Memory page.
	if app:root().platform == "phone" then
		search(app)
		app:type("conversations")
		app:key("enter")
		t.equal(app:route(), "Conversations")
		return
	end
	search(app, 1440)
	app:type("memory")
	app:assert_hittable(visible_button(app, "Memory"))
	app:take_events()
	app:key("enter")
	local destination = app:route()
	t.equal(destination, 'Plugin { plugin: "heiko-luau-plugins", page: "luau-plugins", params: {"entry": "heiko-memory", "owner": "agent-0199b283-f06a-722b-8c75-476700ee1000", "page": "notes"} }')
	local events = app:take_events()
	t.equal(#events, 1)
	local fetch = assert(events[1].PluginFetch)
	t.equal(fetch.plugin, "heiko-luau-plugins")
	t.equal(fetch.query, {
		view = "page", decide = false, drafts = {}, page = "notes", plugin = "heiko-memory",
		scope = { owner = "agent-0199b283-f06a-722b-8c75-476700ee1000" }, params = {},
	})
end)
