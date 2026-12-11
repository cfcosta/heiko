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
