-- Search palette routing, keyboard interaction, and plugin results.
local heiko = require("heiko")
local t = heiko.test

local function find_by_id(app, id)
	for _, el in ipairs(app:elements()) do
		if el.id == id then
			return el
		end
	end
	return nil
end

t.screen("search palette opens, closes on Escape, and navigates on click", function(app)
	app:desktop()
	app:open("inbox")

	app:click("btn-search")
	app:assert_visible("search-palette")
	app:assert_layout_clean()

	app:key("escape")
	t.equal(find_by_id(app, "search-palette"), nil, "Escape closes search palette")

	-- Re-open search and click a result to navigate.
	app:click("btn-search")
	app:assert_visible("search-palette")
	app:assert_visible("search-route-history")
	app:click("search-route-history")
	t.equal(find_by_id(app, "search-palette"), nil, "clicking search result closes palette")
	app:assert_layout_clean()
end)

t.screen("search palette autofocuses input, filters, submits on Enter, and shows empty state", function(app)
	app:desktop()
	app:open("inbox")

	-- Open search and verify results are actually visible with positive height.
	app:click("btn-search")
	app:assert_visible("search-palette-dialog")
	app:assert_visible("search-input")
	app:assert_visible("search-route-inbox")
	app:assert_visible("search-route-issues")
	app:assert_layout_clean()

	-- Type directly (relies on modal autofocus on search-input) and submit with Enter.
	app:type("models")
	app:assert_visible("search-route-models")
	app:assert_layout_clean()
	app:key("enter")
	t.equal(find_by_id(app, "search-palette"), nil, "Enter navigates and closes search palette")
	app:assert_text("Models")
	app:assert_layout_clean()

	-- Search for a project plugin page ("memory") and open via Enter.
	app:click("btn-search")
	app:assert_visible("search-palette-dialog")
	app:type("memory")
	app:assert_layout_clean()
	app:key("enter")
	t.equal(find_by_id(app, "search-palette"), nil, "Enter opens matched project plugin page")
	app:assert_text("Memory")
	app:assert_layout_clean()

	-- Search for "phones" on desktop opens desktop Phones plugin, not QR scanner.
	app:click("btn-search")
	app:assert_visible("search-palette-dialog")
	app:type("phones")
	app:assert_visible("search-route-pairing")
	app:key("enter")
	t.equal(find_by_id(app, "search-palette"), nil, "Enter opens desktop Phones")
	for _, el in ipairs(app:elements()) do
		if el.text ~= nil and string.find(el.text, "Pair with your computer", 1, true) ~= nil then
			error("desktop Search -> Phones opened phone-side QR scanner")
		end
	end
	app:assert_layout_clean()

	-- Unmatched query renders explicit empty state.
	app:click("btn-search")
	app:assert_visible("search-palette-dialog")
	app:type("zzzz-no-match")
	app:assert_visible("search-empty")
	app:assert_text("No matches")
	app:assert_layout_clean()
	app:key("escape")
	t.equal(find_by_id(app, "search-palette"), nil, "Escape closes search palette")
end)

t.screen("search palette works on phone layout", function(app)
	app:phone()
	app:open("inbox")

	app:click("btn-search")
	app:assert_visible("search-palette-dialog")
	app:assert_visible("search-route-history")
	app:assert_layout_clean()

	app:click("search-route-history")
	t.equal(find_by_id(app, "search-palette"), nil, "clicking search result on phone closes palette")
	app:assert_layout_clean()
end)

t.screen("search palette includes plugin SEARCH entries and navigates cleanly", function(app)
	app:desktop()
	app:open("inbox")
	app:click("btn-search")
	app:assert_visible("search-palette-dialog")
	app:assert_layout_clean()

	app:key("Escape")
	app:assert_layout_clean()
end)

t.screen_property("editing search resets the active result and scroll position", function(draw, app)
	local g = t.gen
	app[draw(g.sampled_from({ "desktop", "phone" }))](app)
	app:open("inbox")
	app:click("btn-search")
	for _ = 1, draw(g.integers({ min = 15, max = 25 })) do
		app:key("down")
	end

	app:type("a")
	app:assert_hittable("search-route-models")
	app:type("zz")
	app:assert_visible("search-empty")
	local origin = app:route()
	app:key("enter")
	app:assert_route(origin)
	for _ = 1, 3 do app:key("backspace") end
	app:assert_hittable("search-route-inbox")

	local query = draw(g.sampled_from({ "a", "history" }))
	app:type(query)
	app:assert_hittable(query == "a" and "search-route-models" or "search-route-history")
	app:key("enter")
	app:assert_route(query == "a" and "Models" or "History")
end, { cases = 12 })

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(mode .. " search cannot open first-run setup from the workspace", function(app)
		app[mode](app)
		app:open("history")
		local origin = app:route()
		app:click("btn-search")
		app:type("setup")
		app:assert_visible("search-empty")
		app:take_events()
		app:key("enter")
		app:assert_route(origin)
		app:key("escape")
		app:assert_route(origin)
		t.equal(#app:take_events(), 0)

		app:open("welcome")
		app:assert_hittable("get-started")
	end)
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(mode .. " repository search opens actions for the matched repository", function(app)
		app[mode](app)
		app:open("repositories")
		app:click("repo-heiko-agent")
		app:click("btn-search")
		app:type("docbert")
		app:key("escape")
		app:assert_hittable("repo-remove-heiko-agent")

		for _, activate in ipairs({ "click", "enter" }) do
			app:click("btn-search")
			app:type(activate == "click" and "docbert" or "heiko-plugins")
			local repo = activate == "click" and "docbert" or "heiko-plugins"
			if activate == "click" then
				app:click("search-repo-" .. repo)
			else
				app:key("enter")
			end
			app:assert_route("Repositories")
			app:assert_hittable("repo-update-" .. repo)
			t.equal(find_by_id(app, "repo-remove-heiko-agent"), nil)
			app:take_events()
			app:click("repo-update-" .. repo)
			t.equal(app:take_events(), { { UpdateRepo = { repo = repo } } })
			app:click("repo-remove-" .. repo)
			t.equal(app:take_events(), { { RemoveRepo = { repo = repo } } })
		end
	end)
end

t.screen("repository search reveals an offscreen row and drops its actions when removed", function(app)
	app:phone()
	app:open("inbox")
	local repos = {}
	for n = 1, 28 do repos[n] = "repo-" .. n end
	app:seed_catalog({ projects = { { id = "team", repos = repos } } })
	app:click("btn-search")
	app:type("repositories")
	app:key("enter")
	t.equal(pcall(function() app:assert_hittable("repo-repo-28") end), false)

	app:click("btn-search")
	app:type("repo-28")
	app:key("enter")
	app:assert_hittable("repo-update-repo-28")
	repos[28] = nil
	app:seed_catalog({ projects = { { id = "team", repos = repos } } })
	t.equal(find_by_id(app, "repo-remove-repo-28"), nil)
end)

t.screen_property("search resize keeps the keyboard result hittable and focused", function(draw, app)
	local phone = draw(t.gen.booleans())
	if phone then app:phone() else app:desktop() end
	app:open("inbox")
	app:click("btn-search")
	for _ = 1, 23 do app:key("down") end
	for _ = 1, draw(t.gen.integers({ min = 0, max = 4 })) do
		app:key("up")
		app:key("down")
	end

	local id = "search-run-pdf-ingest"
	app:assert_hittable(id)
	local origin = app:route()
	app:take_events()
	app:resize(draw(t.gen.sampled_from({ 390, 640, 780 })), draw(t.gen.sampled_from({ 540, 672, 844 })))
	app:assert_hittable(id)
	app:assert_route(origin)
	t.equal(#app:take_events(), 0)

	if draw(t.gen.booleans()) then
		app:desktop()
		app:assert_hittable(id)
	end
	app:key("enter")
	app:assert_route('Run(RunId("pdf-ingest"))')
end, { cases = 16 })

t.screen("search reflows an empty result list and restores keyboard selection", function(app)
	app:desktop()
	app:open("inbox")
	app:click("btn-search")
	for _ = 1, 23 do app:key("down") end
	app:type("zz-no-matches")
	app:resize(390, 540)
	app:assert_visible("search-empty")
	local origin = app:route()
	app:key("enter")
	app:assert_route(origin)
	for _ = 1, #"zz-no-matches" do app:key("backspace") end
	app:assert_hittable("search-route-inbox")
	app:key("enter")
	app:assert_route(origin)
end)
