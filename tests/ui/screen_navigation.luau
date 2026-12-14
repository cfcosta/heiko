-- Desktop sidebar, project switching, history, and phone navigation.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

local function rail_button(app, label)
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == label and el.x < 244 then
			return el
		end
	end
	return nil
end

local function click_rail_button(app, label)
	local btn = assert(rail_button(app, label), "missing sidebar button: " .. label)
	app:assert_hittable(btn.id)
	app:click(btn.id)
	return btn
end

local function rail_run_buttons(app)
	local skip = {
		["heiko-agent"] = true, ["docbert"] = true, ["homelab"] = true,
		["Add project"] = true, ["New run"] = true, ["Inbox"] = true,
		["Issues"] = true, ["Workspace"] = true, ["Repositories"] = true,
		["Plugins"] = true, ["History"] = true, ["Phones"] = true,
		["Models and accounts"] = true, ["Search"] = true, ["Active work"] = true,
		["MCP servers"] = true, ["Agents"] = true, ["Memory"] = true,
		["Constitution"] = true, ["Suggested"] = true, ["Decide"] = true,
		["Direnv"] = true, ["heiko-agent (Off)"] = true,
	}
	local out = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "button"
			and el.x < 244
			and not skip[el.text]
			and string.sub(el.text, 1, 14) ~= "Collapse runs "
			and string.sub(el.text, 1, 12) ~= "Expand runs "
			and string.sub(el.text, 1, 6) ~= "Inbox "
		then
			table.insert(out, el)
		end
	end
	return out
end

t.screen("desktop sidebar navigates cleanly across every core route", function(app)
	app:resize(1440, 1400)
	app:open("inbox")

	local cases = {
		{ label = "New run", route = "NewRun" },
		{ label = "Repositories", route = "Repositories" },
		{ label = "Issues", prefix = "Issues" },
		{ label = "Plugins", route = "Plugins" },
		{ label = "History", route = "History" },
		{ label = "Phones", prefix = 'Plugin { plugin: "heiko-phones"' },
		{ label = "Models and accounts", route = "Models" },
		{ label = "Inbox", prefix = "Inbox" },
	}
	for _, c in ipairs(cases) do
		local btn = rail_button(app, c.label)
		if btn == nil and c.label == "Inbox" then
			for _, el in ipairs(app:elements()) do
				if el.kind == "button" and el.x < 244 and string.sub(el.text, 1, 5) == "Inbox" then
					btn = el
					break
				end
			end
		end
		t.equal(btn ~= nil, true, "sidebar has button " .. c.label)
		app:assert_hittable(btn.id)
		app:click(btn.id)
		local route = app:route()
		if c.route then
			t.equal(route, c.route, c.label .. " navigates to " .. c.route)
		else
			t.equal(
				string.sub(route, 1, #c.prefix),
				c.prefix,
				c.label .. " navigates to " .. c.prefix .. "*, got: " .. route
			)
		end
		app:assert_layout_clean()
	end
end)

t.screen("sidebar plugin project entries open their plugin pages", function(app)
	app:desktop()
	-- Tall enough that the scrolling sidebar shows every plugin entry
	-- above its footer: a click lands where a person would see the row.
	app:resize(1440, 1400)
	app:open("inbox")

	local plugin_labels = { "Agents", "MCP servers", "Memory", "Constitution" }
	local plugin_buttons = {}
	for _, label in ipairs(plugin_labels) do
		local btn = rail_button(app, label)
		if btn ~= nil then
			table.insert(plugin_buttons, btn)
		end
	end
	t.equal(#plugin_buttons >= 2, true, "sidebar lists project plugin pages")

	for i = 1, math.min(#plugin_buttons, 4) do
		local btn = plugin_buttons[i]
		click_rail_button(app, btn.text)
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

	t.equal(rail_button(app, "docbert") ~= nil, true, "docbert project switcher button is visible")
	app:take_events()
	click_rail_button(app, "docbert")
	app:assert_layout_clean()

	-- Clicking `+` ("Add project") opens the New project popover.
	click_rail_button(app, "Add project")
	app:assert_text("New project")
	t.equal(ui.find_button(app, "Create project") ~= nil, true, "Create project button is shown")
	t.equal(ui.find_button(app, "Cancel") ~= nil, true, "Cancel button is shown")
	app:assert_layout_clean()
end)

t.screen("phone navigation uses drawer, bottom tabs, and back button", function(app)
	app:phone()
	app:open("inbox")
	app:assert_layout_clean()

	-- Open phone drawer via More tab, open More options, and navigate to Models.
	ui.click_button(app, "More")
	t.equal(ui.find_button(app, "Close menu") ~= nil, true, "phone drawer opens")
	app:assert_layout_clean()

	ui.click_button(app, "More options")
	t.equal(ui.find_button(app, "Close menu"), nil, "navigating closes phone drawer")
	app:assert_route("More")
	app:assert_layout_clean()

	ui.click_button(app, "Models and accounts")
	t.equal(app:route(), "Models", "More menu Models button navigates to Models")
	app:assert_layout_clean()

	-- Back button returns to More.
	t.equal(ui.find_button(app, "Back") ~= nil, true, "Back button is visible")
	ui.click_button(app, "Back")
	t.equal(app:route(), "More", "Back button returns to More")
	app:assert_layout_clean()

	-- Bottom tab Inbox returns to Inbox.
	ui.click_button(app, "Inbox")
	t.equal(string.sub(app:route(), 1, 5), "Inbox", "Inbox tab returns to Inbox")
	app:assert_layout_clean()

	-- Phone top-bar `+` ("New run") opens NewRun.
	ui.click_button(app, "New run")
	t.equal(app:route(), "NewRun", "phone + button opens NewRun")
	app:assert_layout_clean()
end)

t.screen("selecting runs on the sidebar navigates between runs", function(app)
	app:resize(1440, 1400)
	app:open("inbox")

	local nav_runs = rail_run_buttons(app)
	t.equal(#nav_runs >= 2, true, "sidebar lists at least two runs")

	app:click(nav_runs[1].id)
	local first_route = app:route()
	t.equal(string.sub(first_route, 1, 10), 'Run(RunId(', "clicking first sidebar run navigates to it")
	app:assert_layout_clean()

	app:click(nav_runs[2].id)
	local second_route = app:route()
	t.equal(string.sub(second_route, 1, 10), 'Run(RunId(', "clicking second sidebar run switches to it")
	t.equal(second_route ~= first_route, true, "clicking second sidebar run navigates to a different run")
	app:assert_layout_clean()
end)

t.screen("sidebar renders Issues exactly once and Phones opens desktop heiko-phones page", function(app)
	app:resize(1440, 1400)
	app:open("inbox")

	local issues_count = 0
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == "Issues" and el.x < 244 then
			issues_count = issues_count + 1
		end
	end
	t.equal(issues_count, 1, "sidebar must show Issues exactly once")

	-- Clicking Phones on desktop opens the desktop heiko-phones plugin page (not Pair(Welcome)).
	click_rail_button(app, "Phones")
	local route = app:route()
	t.equal(string.sub(route, 1, 7), "Plugin ", "desktop Phones opens heiko-phones plugin route, got " .. route)
	app:assert_layout_clean()
end)

t.screen("sidebar runs tree only nests real child/fork runs, never unrelated runs in same project", function(app)
	app:fresh()
	app:seed_catalog({
		signed_in = true,
		chatgpt_connected = true,
		pull_requests = true,
		default_model = "gpt-6.2-sol",
		models = {
			{ id = "gpt-6.2-sol", name = "GPT-6.2 Sol", provider = "ChatGPT", context = 272000 },
		},
		projects = {
			{
				id = "p-1",
				name = "Demo Project",
				repositories = {
					{ id = "repo-1", name = "demo-repo", trunk = "main" },
				},
			},
		},
	})
	app:seed_run({
		id = "run-orig",
		project = "p-1",
		title = "Review input",
		model = "gpt-6.2-sol",
		phase = "Done",
	})
	app:seed_run({
		id = "run-issue",
		project = "p-1",
		title = "Test project issue creation",
		model = "gpt-6.2-sol",
		phase = "Done",
	})
	app:resize(1440, 1400)
	app:open("inbox")
	app:assert_layout_clean()

	local orig = rail_button(app, "Review input")
	local issue = rail_button(app, "Test project issue creation")
	t.equal(orig ~= nil and issue ~= nil, true, "both independent runs render in sidebar")
	t.equal(orig.x, issue.x, "unrelated runs in same project share the same x (not nested as parent/child)")
end)

t.screen("sidebar run branches collapse independently without navigating", function(app)
	app:fresh()
	app:seed_catalog({
		signed_in = true,
		projects = { { id = "p-1", name = "Demo Project" } },
	})
	for _, run in ipairs({
		{ id = "main-a", title = "First run" },
		{ id = "fork-a", title = "First fork", forked_from = "main-a" },
		{ id = "main-b", title = "Second run" },
		{ id = "fork-b", title = "Second fork", forked_from = "main-b" },
		{ id = "standalone", title = "Standalone run" },
	}) do
		run.project = "p-1"
		app:seed_run(run)
	end
	app:resize(1440, 1400)
	app:open("inbox")
	t.equal(rail_button(app, "First fork") ~= nil, true, "First fork is visible")
	t.equal(rail_button(app, "Second fork") ~= nil, true, "Second fork is visible")
	t.equal(rail_button(app, "Collapse runs under Standalone run"), nil, "a leaf has no disclosure")

	click_rail_button(app, "First fork")
	local open_run = app:route()
	click_rail_button(app, "Collapse runs under First run")
	t.equal(app:route(), open_run, "collapsing leaves the open run on screen")
	t.equal(rail_button(app, "First fork"), nil, "the collapsed fork is hidden")
	t.equal(rail_button(app, "Second fork") ~= nil, true, "Second fork remains visible")
	click_rail_button(app, "First run")
	app:assert_route('Run(RunId("main-a"))')
	t.equal(rail_button(app, "First fork"), nil, "navigating does not expand the branch")
	app:assert_layout_clean()

	app:phone()
	ui.click_button(app, "More")
	t.equal(ui.find_button(app, "Close menu") ~= nil, true, "phone drawer opens")
	t.equal(ui.find_button(app, "First fork"), nil, "the drawer shares the collapse state")
	ui.click_button(app, "Expand runs under First run")
	t.equal(ui.find_button(app, "First fork") ~= nil, true, "expanding reveals First fork")
	t.equal(ui.find_button(app, "Second fork") ~= nil, true, "Second fork stays visible")
	app:assert_layout_clean()
end)

t.screen("history rows navigate to the clicked run", function(app)
	app:desktop()
	app:open("history")
	app:assert_layout_clean()

	local first_row = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.x >= 244 then
			first_row = el
			break
		end
	end
	t.equal(first_row ~= nil, true, "history lists clickable runs")

	app:click(first_row.id)
	local route = app:route()
	t.equal(string.sub(route, 1, 10), 'Run(RunId(', "clicking history row opens that run, got: " .. route)
	app:assert_layout_clean()
end)

t.screen("mobile More menu navigates to repos, plugins, history, and models with back", function(app)
	app:phone()
	local targets = {
		{ label = "Repositories", route = "Repositories" },
		{ label = "Plugins", route = "Plugins" },
		{ label = "History", route = "History" },
		{ label = "Models and accounts", route = "Models" },
	}
	for _, item in ipairs(targets) do
		app:open("more")
		t.equal(ui.find_button(app, item.label) ~= nil, true, "More menu lists " .. item.label)
		app:assert_layout_clean()
		ui.click_button(app, item.label)
		app:assert_route(item.route)
		app:assert_layout_clean()
		ui.click_button(app, "Back")
		app:assert_route("More")
		app:assert_layout_clean()
	end
end)

local function sidebar_buttons(app, label)
	local result = {}
	for _, el in app:elements() do
		if el.kind == "button" and el.text == label and string.sub(el.id, 1, 7) == "client-" then
			table.insert(result, el.id)
		end
	end
	return result
end

local function desktop_sidebar_buttons(app, label)
	local has_rail = false
	for _, el in app:elements() do
		if el.id == "client-list-desktop-sidebar" then
			has_rail = true
			break
		end
	end
	if not has_rail then
		return {}
	end
	local result = {}
	for _, el in app:elements() do
		if el.kind == "button" and el.text == label and string.sub(el.id, 1, 7) == "client-" and el.x < 244 then
			table.insert(result, el.id)
		end
	end
	return result
end

t.screen("client_sidebar keeps exact run IDs and the contributed project route", function(app)
	app:resize(1440, 1500)
	app:open("client-sidebar-ready")
	app:take_events()
	local duplicates = desktop_sidebar_buttons(app, "Duplicate sidebar title")
	t.equal(#duplicates, 2)
	assert(duplicates[1] ~= duplicates[2])
	local routes = {}
	for _, id in duplicates do
		app:click(id)
		routes[app:route()] = true
	end
	t.equal(routes['Run(RunId("sidebar-topic-a"))'], true)
	t.equal(routes['Run(RunId("sidebar-topic-b"))'], true)
	local latest = app:route()
	local contributed = desktop_sidebar_buttons(app, "MCP servers")
	t.equal(#contributed, 1)
	app:click(contributed[1])
	t.equal(app:route(), 'Plugin { plugin: "heiko-mcp", page: "servers", params: {"project": "heiko-agent"} }')
	t.equal(app:root().owner.package, "heiko-default-root")
	t.equal(app:root().body_adapter, false)
	app:open("client-sidebar-back")
	t.equal(app:route(), latest)
	t.equal(#app:take_events(), 0)
end)

t.screen("client_sidebar keeps collapsed groups across the desktop breakpoint", function(app)
	app:resize(720, 1500)
	app:open("client-sidebar-ready")
	t.equal(#desktop_sidebar_buttons(app, "Duplicate sidebar title"), 2)
	t.equal(#desktop_sidebar_buttons(app, "Nested sidebar run"), 1)
	app:assert_visible("docbert")
	local collapse = desktop_sidebar_buttons(app, "Collapse runs under Duplicate sidebar title")
	t.equal(#collapse, 1)
	app:click(collapse[1])
	t.equal(#desktop_sidebar_buttons(app, "Nested sidebar run"), 0)
	app:resize(719, 1500)
	t.equal(#desktop_sidebar_buttons(app, "Duplicate sidebar title"), 0)
	app:resize(720, 1500)
	t.equal(#desktop_sidebar_buttons(app, "Duplicate sidebar title"), 2)
	t.equal(#desktop_sidebar_buttons(app, "Nested sidebar run"), 0)
	local expand = desktop_sidebar_buttons(app, "Expand runs under Duplicate sidebar title")
	t.equal(#expand, 1)
	app:click(expand[1])
	t.equal(#desktop_sidebar_buttons(app, "Nested sidebar run"), 1)
	t.equal(#app:take_events(), 0)
end)

local function press_phone_nav(app, label)
	local hittable = {}
	for _, key in sidebar_buttons(app, label) do
		if pcall(function() app:assert_hittable(key) end) then
			table.insert(hittable, key)
		end
	end
	t.equal(#hittable, 1, label)
	app:click(hittable[1])
end

t.screen("client_phone_navigation keeps cached projects, tabs and nested Back on the phone", function(app)
	app:resize(390, 844)
	app:open("client-phone-navigation-cached")
	t.equal(app:root().owner.package, "heiko-default-root")
	app:take_events()
	press_phone_nav(app, "Menu")
	app:assert_visible("Navigation menu")
	press_phone_nav(app, "Phone project B")
	local selection = app:take_events()
	t.equal(#selection, 1)
	assert(table.find(selection[1].OpenProjects, "phone-nav-b"))

	press_phone_nav(app, "Inbox")
	t.equal(app:route(), "Inbox { done: false, item: None }")
	press_phone_nav(app, "Issues")
	assert(app:route():find("^Issues"))
	press_phone_nav(app, "Runs")
	t.equal(app:route(), "Runs")
	press_phone_nav(app, "More")
	press_phone_nav(app, "More options")
	t.equal(app:route(), "More")

	press_phone_nav(app, "Runs")
	press_phone_nav(app, "More")
	press_phone_nav(app, "Cached phone detail")
	t.equal(app:route(), 'Run(RunId("phone-nav-task"))')
	press_phone_nav(app, "More")
	app:open("client-phone-navigation-back")
	t.equal(app:route(), 'Run(RunId("phone-nav-task"))')
	t.equal(#sidebar_buttons(app, "Close menu"), 0)
	app:open("client-phone-navigation-back")
	t.equal(app:route(), "Runs")
	t.equal(#app:take_events(), 0)
end)

t.screen("client_phone_navigation composes compact preview and switches cleanly at 720 pixels", function(app)
	app:resize(719, 844)
	app:open("client-phone-navigation-cached")
	press_phone_nav(app, "Menu")
	app:assert_visible("Navigation menu")
	app:resize(720, 844)
	t.equal(#sidebar_buttons(app, "Close menu"), 0)
	t.equal(#sidebar_buttons(app, "Menu"), 0)
	app:resize(719, 844)
	t.equal(#sidebar_buttons(app, "Menu"), 1)
	t.equal(#sidebar_buttons(app, "Close menu"), 0)
	app:preview()
	t.equal(#sidebar_buttons(app, "Menu"), 1)
	press_phone_nav(app, "More")
	app:assert_visible("Navigation menu")
	press_phone_nav(app, "Close menu")
	t.equal(app:route(), "Inbox { done: false, item: None }")
	t.equal(app:root().owner.contribution, "window")
end)

local function list_row(app, text)
	for _, el in app:elements() do
		if el.kind == "button" and el.text == text and string.sub(el.id, 1, 7) == "client-" then
			return el
		end
	end
	return nil
end

t.screen("client_phone_lists restores the last run and exact scroll position after Back", function(app)
	app:resize(390, 844)
	app:open("client-phone-lists-runs")
	local root = app:root()
	t.equal(root.owner.package, "heiko-default-root")
	t.equal(root.body_adapter, false)
	app:take_events()
	t.equal(list_row(app, "Other project only"), nil)
	app:open("client-phone-lists-last-run")
	local last = assert(list_row(app, "Cached run 200"))
	app:assert_hittable(last.id)
	app:click(last.id)
	t.equal(app:route(), 'Run(RunId("phone-list-run-200"))')
	press_phone_nav(app, "Back")
	t.equal(app:route(), "Runs")
	local restored = assert(list_row(app, "Cached run 200"))
	t.equal(restored.id, last.id)
	assert(math.abs(restored.y - last.y) <= 1)
	t.equal(list_row(app, "Other project only"), nil)
	t.equal(#app:take_events(), 0)
end)

t.screen("client_phone_lists opens the exact More destinations and updates project scope", function(app)
	app:resize(390, 844)
	app:open("client-phone-lists-more")
	t.equal(app:root().owner.package, "heiko-default-root")
	t.equal(app:root().body_adapter, false)
	app:take_events()
	for _, case in {{"Repositories", "Repositories"}, {"Plugins", "Plugins"}, {"History", "History"}, {"Models and accounts", "Models"}} do
		press_phone_nav(app, case[1])
		t.equal(app:route(), case[2])
		press_phone_nav(app, "Back")
		t.equal(app:route(), "More")
	end
	t.equal(#app:take_events(), 0)

	local contributed = sidebar_buttons(app, "MCP servers")
	if app:root().platform == "desktop" then
		t.equal(#contributed, 1)
		app:click(contributed[1])
		t.equal(app:route(), 'Plugin { plugin: "heiko-mcp", page: "servers", params: {"project": "phone-lists-work"} }')
		press_phone_nav(app, "Back")
	end
	app:open("client-phone-lists-other-project")
	t.equal(app:route(), "Inbox { done: false, item: None }")
	press_phone_nav(app, "More")
	press_phone_nav(app, "More options")
	t.equal(app:route(), "More")
	if app:root().platform == "desktop" then
		local next = sidebar_buttons(app, "MCP servers")
		t.equal(#next, 1)
		assert(next[1] ~= contributed[1])
		app:click(next[1])
		t.equal(app:route(), 'Plugin { plugin: "heiko-mcp", page: "servers", params: {"project": "phone-lists-other"} }')
	end
	local events = app:take_events()
	t.equal(#events, 1)
	assert(table.find(events[1].OpenProjects, "phone-lists-other"))
end)
