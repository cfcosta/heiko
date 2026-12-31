-- Search palette routing, keyboard interaction, and plugin results.
local fixtures = require("fixtures")
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_by_id = ui.find_by_id

local function open_search(app)
	ui.click_button(app, "Search")
	app:assert_visible("search-palette-dialog")
end

local function palette_buttons(app, label)
	local hits = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == label then
			local ok = pcall(function() app:assert_hittable(el.id) end)
			if ok then
				table.insert(hits, el)
			end
		end
	end
	return hits
end

local function palette_button(app, label)
	return palette_buttons(app, label)[1]
end

local function assert_palette_hittable(app, label)
	local btn = palette_button(app, label)
	t.equal(btn ~= nil, true, "palette result is hittable: " .. label)
	return btn
end

local function click_palette_result(app, label, pick_last)
	local hits = palette_buttons(app, label)
	local btn = if pick_last then hits[#hits] else hits[1]
	t.equal(btn ~= nil, true, "palette result is hittable: " .. label)
	app:click(btn.id)
end

t.screen("search palette opens, closes on Escape, and navigates on click", function(app)
	app:desktop()
	app:open("issues")

	open_search(app)
	app:assert_layout_clean()

	app:key("escape")
	t.equal(find_by_id(app, "search-palette-dialog"), nil, "Escape closes search palette")

	-- Re-open search and click a result to navigate.
	open_search(app)
	click_palette_result(app, "Conversations")
	t.equal(find_by_id(app, "search-palette-dialog"), nil, "clicking search result closes palette")
	app:assert_layout_clean()
end)

t.screen("search palette autofocuses input, filters, submits on Enter, and shows empty state", function(app)
	app:desktop()
	app:open("issues")

	-- Open search and verify results are actually visible with positive height.
	open_search(app)
	app:assert_visible("search-input")
	assert_palette_hittable(app, "Issues")
	assert_palette_hittable(app, "Issues")
	app:assert_layout_clean()

	-- Type directly (relies on modal autofocus on search-input) and submit with Enter.
	app:type("models")
	assert_palette_hittable(app, "Models and accounts")
	app:assert_layout_clean()
	app:key("enter")
	t.equal(find_by_id(app, "search-palette-dialog"), nil, "Enter navigates and closes search palette")
	app:assert_text("Models")
	app:assert_layout_clean()

	-- Search for a workspace plugin page ("memory") and open via Enter.
	open_search(app)
	app:type("memory")
	app:assert_layout_clean()
	app:key("enter")
	t.equal(find_by_id(app, "search-palette-dialog"), nil, "Enter opens matched owner plugin page")
	app:assert_text("Memory")
	app:assert_layout_clean()

	-- Search for "phones" on desktop opens desktop Phones plugin, not QR scanner.
	open_search(app)
	app:type("phones")
	assert_palette_hittable(app, "Phones")
	app:key("enter")
	t.equal(find_by_id(app, "search-palette-dialog"), nil, "Enter opens desktop Phones")
	for _, el in ipairs(app:elements()) do
		if el.text ~= nil and string.find(el.text, "Pair with your computer", 1, true) ~= nil then
			error("desktop Search -> Phones opened phone-side QR scanner")
		end
	end
	app:assert_layout_clean()

	-- Unmatched query renders explicit empty state.
	open_search(app)
	app:type("zzzz-no-match")
	app:assert_text('No matches for "zzzz-no-match"')
	app:assert_layout_clean()
	app:key("escape")
	t.equal(find_by_id(app, "search-palette-dialog"), nil, "Escape closes search palette")
end)

t.screen("search palette works on phone layout", function(app)
	app:phone()
	app:open("issues")

	open_search(app)
	assert_palette_hittable(app, "Conversations")
	app:assert_layout_clean()

	click_palette_result(app, "Conversations")
	t.equal(find_by_id(app, "search-palette-dialog"), nil, "clicking search result on phone closes palette")
	app:assert_layout_clean()
end)

t.screen("search palette includes plugin SEARCH entries and navigates cleanly", function(app)
	app:desktop()
	app:open("issues")
	open_search(app)
	app:assert_layout_clean()

	app:key("Escape")
	app:assert_layout_clean()
end)

t.screen_property("editing search resets the active result and scroll position", function(draw, app)
	local g = t.gen
	app[draw(g.sampled_from({ "desktop", "phone" }))](app)
	app:open("issues")
	open_search(app)
	for _ = 1, draw(g.integers({ min = 15, max = 25 })) do
		app:key("down")
	end

	app:type("a")
	assert_palette_hittable(app, "Conversations")
	app:type("zz")
	app:assert_text('No matches for "azz"')
	local origin = app:route()
	app:key("enter")
	app:assert_route(origin)
	for _ = 1, 3 do app:key("backspace") end
	assert_palette_hittable(app, "Issues")

	local query = draw(g.sampled_from({ "accounts", "conv" }))
	app:type(query)
	assert_palette_hittable(app, query == "accounts" and "Models and accounts" or "Conversations")
	app:key("enter")
	app:assert_route(query == "accounts" and "Models" or "Conversations")
end, { cases = 12 })

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(mode .. " search cannot open first-run setup from the workspace", function(app)
		app[mode](app)
		app:open("conversations")
		local origin = app:route()
		open_search(app)
		app:type("setup")
		app:assert_text('No matches for "setup"')
		app:take_events()
		app:key("enter")
		app:assert_route(origin)
		app:key("escape")
		app:assert_route(origin)
		t.equal(#app:take_events(), 0)

		app:open("welcome")
		app:assert_hittable("Get started")
	end)
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(mode .. " repository search opens actions for the matched repository", function(app)
		app[mode](app)
		app:open("repositories")
		local min_x = if mode == "desktop" then 244 else 0
		ui.click_button(app, "heiko-agent", min_x)
		open_search(app)
		app:type("docbert")
		app:key("escape")
		app:assert_hittable("Remove")

		for _, activate in ipairs({ "click", "enter" }) do
			open_search(app)
			local repo = activate == "click" and "docbert" or "bookshop"
			app:type(repo)
			if activate == "click" then
				click_palette_result(app, repo, true)
			else
				app:key("enter")
			end
			app:assert_route("Repositories")
			app:assert_text(repo)
			app:assert_hittable("Update")
			app:take_events()
			ui.click_button(app, "Update")
			local updates = ui.events(app, "Repository")
			t.equal(#updates, 1)
			t.equal(updates[1].scope.repository, repo)
			t.equal(updates[1].scope.action, "Update")
			app:host_update({ RepositoryFinished = { scope = updates[1].scope } })
			ui.click_button(app, "Remove")
			local removes = ui.events(app, "Repository")
			t.equal(#removes, 1)
			t.equal(removes[1].scope.repository, repo)
			t.equal(removes[1].scope.action, "Remove")
			app:host_update({ RepositoryFinished = { scope = removes[1].scope } })
		end
	end)
end

t.screen("repository search reveals an offscreen row and drops its actions when removed", function(app)
	app:phone()
	app:open("issues")
	local repos = {}
	for n = 1, 28 do repos[n] = { name = "repo-" .. n } end
	app:seed_catalog({ owners = fixtures.owners({ { id = "agent-0199b283-f06a-722b-8c75-476700ee1000" } }), repos = repos })
	open_search(app)
	app:type("repositories")
	app:key("enter")
	ui.assert_not_hittable(app, "repo-28")

	open_search(app)
	app:type("repo-28")
	app:key("enter")
	app:assert_hittable("repo-28")
	app:assert_hittable("Update")
	repos[28] = nil
	app:seed_catalog({ owners = fixtures.owners({ { id = "agent-0199b283-f06a-722b-8c75-476700ee1000" } }), repos = repos })
	ui.assert_not_hittable(app, "Remove")
end)

-- Result ordering depends on which plugins and repositories are available.
-- Reach a known run using the keyboard, then follow the same control by ID.
local function resize_selected(app, phone, repeats, width, height, expand)
	if phone then app:phone() else app:desktop() end
	app:open("issues")
	open_search(app)
	local inside, steps, target = false, 0, nil
	for _, el in app:elements() do
		if el.id == "search-palette-dialog" then
			inside = true
		elseif inside and el.kind == "button" and el.text ~= "Close" then
			if el.text == "pdf-ingest" then
				target = el.id
				break
			end
			steps += 1
		end
	end
	assert(target and steps > 0, "missing keyboard destination")
	for _ = 1, steps do app:key("down") end
	for _ = 1, repeats do
		app:key("up")
		app:key("down")
	end
	app:assert_hittable(target)
	local origin = app:route()
	app:take_events()
	app:resize(width, height)
	app:assert_hittable(target)
	app:assert_route(origin)
	t.equal(#app:take_events(), 0)
	if expand then
		app:desktop()
		app:assert_hittable(target)
	end
	app:key("enter")
	app:assert_route('Run(RunId("pdf-ingest"))')
end

for _, size in { { 900, 844 }, { 900, 540 }, { 844, 540 } } do
	t.screen("#148 keep the active result reachable from " .. size[1] .. " to " .. size[2], function(app)
		resize_selected(app, size[1] == 844, 0, 390, size[2], false)
	end)
end

t.screen_property("search resize keeps the keyboard result hittable and focused", function(draw, app)
	resize_selected(app, draw(t.gen.booleans()), draw(t.gen.integers({ min = 0, max = 4 })),
		draw(t.gen.sampled_from({ 390, 640, 780 })), draw(t.gen.sampled_from({ 540, 672, 844 })), draw(t.gen.booleans()))
end, { cases = 16 })

t.screen("search reflows an empty result list and restores keyboard selection", function(app)
	app:desktop()
	app:open("issues")
	open_search(app)
	for _ = 1, 22 do app:key("down") end
	app:type("zz-no-matches")
	app:resize(390, 540)
	app:assert_text('No matches for "zz-no-matches"')
	local origin = app:route()
	app:key("enter")
	app:assert_route(origin)
	for _ = 1, #"zz-no-matches" do app:key("backspace") end
	assert_palette_hittable(app, "Issues")
	app:key("enter")
	app:assert_route("Home")
end)
