-- Desktop sidebar, project switching, history, and phone navigation.
local heiko = require("heiko")
local t = heiko.test
local find_by_id = require("ui").find_by_id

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
	-- Tall enough that the scrolling sidebar shows every plugin entry
	-- above its footer: a click lands where a person would see the row.
	app:resize(1440, 1400)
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

t.screen("selecting runs on the sidebar navigates between runs", function(app)
	app:desktop()
	app:open("inbox")

	local nav_runs = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 8) == "nav-run-" then
			table.insert(nav_runs, el)
		end
	end
	t.equal(#nav_runs >= 2, true, "sidebar lists at least two runs")

	local first_id = string.sub(nav_runs[1].id, 9)
	app:click(nav_runs[1].id)
	t.equal(app:route(), 'Run(RunId("' .. first_id .. '"))', "clicking first sidebar run navigates to it")
	app:assert_layout_clean()

	local second_id = string.sub(nav_runs[2].id, 9)
	app:click(nav_runs[2].id)
	t.equal(app:route(), 'Run(RunId("' .. second_id .. '"))', "clicking second sidebar run switches to it")
	app:assert_layout_clean()
end)

t.screen("sidebar renders Issues exactly once and Phones opens desktop heiko-phones page", function(app)
	app:desktop()
	app:open("inbox")

	local issues_count = 0
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == "Issues" then
			issues_count = issues_count + 1
		end
	end
	t.equal(issues_count, 1, "sidebar must show Issues exactly once")

	-- Clicking Phones on desktop opens the desktop heiko-phones plugin page (not Pair(Welcome)).
	app:click("nav-pairing")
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
	app:desktop()
	app:open("inbox")
	app:assert_layout_clean()

	local orig = find_by_id(app, "nav-run-run-orig")
	local issue = find_by_id(app, "nav-run-run-issue")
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
	app:desktop()
	app:open("inbox")
	app:assert_visible("nav-run-fork-a")
	app:assert_visible("nav-run-fork-b")
	t.equal(find_by_id(app, "run-tree-toggle-standalone"), nil, "a leaf has no disclosure")

	app:click("nav-run-fork-a")
	local open_run = app:route()
	app:assert_hittable("run-tree-toggle-main-a")
	app:click("run-tree-toggle-main-a")
	t.equal(app:route(), open_run, "collapsing leaves the open run on screen")
	t.equal(find_by_id(app, "nav-run-fork-a"), nil, "the collapsed fork is hidden")
	app:assert_visible("nav-run-fork-b")
	app:click("nav-run-main-a")
	app:assert_route('Run(RunId("main-a"))')
	t.equal(find_by_id(app, "nav-run-fork-a"), nil, "navigating does not expand the branch")
	app:assert_layout_clean()

	app:phone()
	app:click("tab-more")
	app:assert_visible("phone-drawer-panel")
	t.equal(find_by_id(app, "drawer-nav-run-fork-a"), nil, "the drawer shares the collapse state")
	app:click("drawer-run-tree-toggle-main-a")
	app:assert_visible("drawer-nav-run-fork-a")
	app:assert_visible("drawer-nav-run-fork-b")
	app:assert_layout_clean()
end)

t.screen("history rows navigate to the clicked run", function(app)
	app:desktop()
	app:open("history")
	app:assert_layout_clean()

	local first_row = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 12) == "history-run-" then
			first_row = el
			break
		end
	end
	t.equal(first_row ~= nil, true, "history lists clickable runs")

	local run_id = string.sub(first_row.id, 13)
	app:click(first_row.id)
	t.equal(app:route(), 'Run(RunId("' .. run_id .. '"))', "clicking history row opens that run")
	app:assert_layout_clean()
end)

t.screen("mobile More menu navigates to repos, plugins, history, and models with back", function(app)
	app:phone()
	local targets = {
		{ key = "more-repos", route = "Repositories" },
		{ key = "more-plugins", route = "Plugins" },
		{ key = "more-history", route = "History" },
		{ key = "more-models", route = "Models" },
	}
	for _, item in ipairs(targets) do
		app:open("more")
		app:assert_visible(item.key)
		app:assert_layout_clean()
		app:click(item.key)
		app:assert_route(item.route)
		app:assert_layout_clean()
		app:click("btn-back")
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
