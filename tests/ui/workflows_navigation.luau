-- End-to-end navigation, sidebar, project switcher, search palette,
-- inspector, and phone shell workflows driven through headless Rune (`t.screen`).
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

t.screen("desktop sidebar navigates cleanly across every core route", function(app)
	app:desktop()
	app:open("inbox")

	local cases = {
		{ id = "nav-new-run", route = "NewRun" },
		{ id = "nav-repositories", route = "Repositories" },
		{ id = "nav-issues", prefix = "Issues" },
		{ id = "nav-plugins", route = "Plugins" },
		{ id = "nav-history", route = "History" },
		{ id = "nav-pairing", prefix = 'Plugin { plugin: "heiko-phones"' },
		{ id = "nav-models", route = "Models" },
		{ id = "nav-inbox", prefix = "Inbox" },
	}
	for _, c in ipairs(cases) do
		app:click(c.id)
		local route = app:route()
		if c.route then
			t.equal(route, c.route, c.id .. " navigates to " .. c.route)
		else
			t.equal(
				string.sub(route, 1, #c.prefix),
				c.prefix,
				c.id .. " navigates to " .. c.prefix .. "*, got: " .. route
			)
		end
		app:assert_layout_clean()
	end
end)

t.screen("sidebar plugin project entries open their plugin pages", function(app)
	app:desktop()
	app:open("inbox")

	local plugin_buttons = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 11) == "nav-plugin-" then
			table.insert(plugin_buttons, el)
		end
	end
	t.equal(#plugin_buttons >= 2, true, "sidebar lists project plugin pages")

	for i = 1, math.min(#plugin_buttons, 4) do
		local btn = plugin_buttons[i]
		app:click(btn.id)
		local route = app:route()
		t.equal(
			string.sub(route, 1, 7),
			"Plugin ",
			"clicking " .. btn.text .. " opens a Plugin route, got: " .. route
		)
		app:assert_layout_clean()
	end
end)

t.screen("project switcher switches projects and plus button opens new project setup", function(app)
	app:desktop()
	app:open("inbox")

	app:assert_visible("project-docbert")
	app:take_events()
	app:click("project-docbert")
	app:assert_layout_clean()

	-- Clicking `+` opens Setup(Repos) for a new project.
	app:click("btn-add-project")
	t.equal(app:route(), "Setup(Repos)", "clicking + opens Setup(Repos)")
	app:assert_visible("input-project-name")
	app:assert_layout_clean()
end)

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
	local target = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 14) == "search-result-" then
			target = el
			break
		end
	end
	if target ~= nil then
		app:click(target.id)
		t.equal(find_by_id(app, "search-palette"), nil, "clicking search result closes palette")
		app:assert_layout_clean()
	end
end)

t.screen("inspector toggles open and closed on desktop run screen", function(app)
	app:desktop()
	app:open("run")

	app:assert_visible("btn-inspector")
	app:assert_visible("shell-inspector")

	app:click("btn-inspector")
	t.equal(find_by_id(app, "shell-inspector"), nil, "clicking Details hides inspector")
	app:assert_layout_clean()

	app:click("btn-inspector")
	app:assert_visible("shell-inspector")
	app:assert_layout_clean()
end)

t.screen("phone navigation uses drawer, bottom tabs, and back button", function(app)
	app:phone()
	app:open("inbox")
	app:assert_layout_clean()

	-- Open phone drawer via More tab or drawer button and navigate to Models.
	app:click("tab-more")
	app:assert_visible("phone-drawer-panel")
	app:assert_layout_clean()

	app:click("drawer-nav-models")
	t.equal(app:route(), "Models", "drawer Models button navigates to Models")
	t.equal(find_by_id(app, "phone-drawer-panel"), nil, "navigating closes phone drawer")
	app:assert_layout_clean()

	-- Back button returns to Inbox.
	app:assert_visible("btn-back")
	app:click("btn-back")
	t.equal(string.sub(app:route(), 1, 5), "Inbox", "Back button returns to Inbox")
	app:assert_layout_clean()

	-- Phone top-bar `+` opens NewRun.
	app:click("phone-new-run-btn")
	t.equal(app:route(), "NewRun", "phone + button opens NewRun")
	app:assert_layout_clean()
end)
