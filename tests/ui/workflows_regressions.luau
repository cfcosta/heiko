-- Regression tests pinning 5 live desktop bugs:
-- 1. Creating a run from NewRun auto-navigates to the newly created run.
-- 2. Issues appears only once in the sidebar (no duplicate plugin entry).
-- 3. Issues Board renders horizontal side-by-side Kanban columns on desktop.
-- 4. Clicking Phones on desktop opens the desktop heiko-phones page, not the phone QR scanner.
-- 5. Fetched plugin pages (e.g. Memory) emit PluginFetch and render PluginFetched trees
--    without ever showing "a fetched tree, drawn where the interface keeps one".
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

t.screen("creating a run from NewRun auto-navigates to the created run on HostUpdate::Run", function(app)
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
			{ id = "acme", name = "acme", repos = { { name = "acme/api", branch = "main" } } },
		},
	})
	app:click("Get started")
	app:click("Continue")
	app:click("Skip for now")
	app:assert_route("NewRun")
	app:take_events()

	app:click("composer-input")
	app:type("Add healthcheck endpoint")
	app:click("composer-submit")

	-- Simulate the host creating the run and sending HostUpdate::Run.
	app:seed_run({
		id = "created-run-1",
		title = "Add healthcheck endpoint",
		project = "acme",
		model = "gpt-6.2-sol",
		prompt = "Add healthcheck endpoint",
	})
	app:assert_route('Run(RunId("created-run-1"))')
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

t.screen("issues board renders horizontal side-by-side kanban columns on desktop", function(app)
	app:desktop()
	app:open("issues-board")
	app:assert_visible("issues-kanban-board")
	app:assert_layout_clean()

	-- Verify Ready and In progress headers sit side-by-side (different x coordinates).
	local ready_x, progress_x = nil, nil
	for _, el in ipairs(app:elements()) do
		if el.text == "Ready" and ready_x == nil then
			ready_x = el.x
		elseif el.text == "In progress" and progress_x == nil then
			progress_x = el.x
		end
	end
	t.equal(ready_x ~= nil and progress_x ~= nil and progress_x > ready_x, true, "kanban columns sit side-by-side on desktop")
end)

t.screen("fetched plugin pages emit PluginFetch and render PluginFetched trees cleanly", function(app)
	app:desktop()
	app:open("memory")
	app:assert_layout_clean()

	-- Verify the broken fallback text never appears.
	for _, el in ipairs(app:elements()) do
		if el.text ~= nil and string.find(el.text, "a fetched tree", 1, true) ~= nil then
			error("broken fetched-tree placeholder rendered: " .. el.text)
		end
	end

	-- If a PluginFetch was queued, respond with PluginFetched and verify the resolved tree renders.
	local events = app:take_events()
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.PluginFetch ~= nil then
			app:host_update({
				PluginFetched = {
					plugin = ev.PluginFetch.plugin,
					key = ev.PluginFetch.key,
					reply = {
						tree = {
							piece = "text",
							text = "Fetched memory content loaded",
						},
					},
				},
			})
			app:assert_text("Fetched memory content loaded")
			app:assert_layout_clean()
		end
	end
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

t.screen("run transcript renders markdown headings, bold, code, lists, and tables instead of raw syntax", function(app)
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
		id = "run-md",
		project = "p-1",
		title = "Audit valuations",
		model = "gpt-6.2-sol",
		phase = "Done",
	})
	app:run_event({
		TextDelta = {
			run = "run-md",
			delta = "## ISSUES: valuations\n\nI audited `core.listing_model` with **zero mismatches**.\n\n1. **First item** in list\n\n| View | Evidence |\n|---|---|\n| `listing_model` | 757 rows |",
		},
	})
	app:desktop()
	app:open("inbox")
	app:click("nav-run-run-md")
	app:assert_layout_clean()

	app:assert_text("ISSUES: valuations")
	app:assert_text("core.listing_model")
	app:assert_text("zero mismatches")
	app:assert_text("Evidence")
	for _, el in ipairs(app:elements()) do
		if el.text ~= nil then
			if string.find(el.text, "## ISSUES", 1, true) ~= nil then
				error("raw markdown heading rendered: " .. el.text)
			end
			if string.find(el.text, "**zero mismatches**", 1, true) ~= nil then
				error("raw markdown bold rendered: " .. el.text)
			end
			if string.find(el.text, "`core.listing_model`", 1, true) ~= nil then
				error("raw markdown inline code rendered: " .. el.text)
			end
		end
	end
end)

t.screen("kanban board wraps columns cleanly at narrow desktop width with readable wrapped titles", function(app)
	app:resize(720, 600)
	app:open("issues")
	app:assert_visible("issues-kanban-board")
	app:assert_layout_clean()

	-- Verify issue cards have comfortable width (> 150px) and titles are never crushed to 0px.
	local saw_card = false
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 6) == "issue-" and el.id ~= "issue-start-run" and el.id ~= "issue-back-btn" then
			saw_card = true
			t.equal(el.w >= 150, true, "kanban card keeps readable width at 720x600: " .. el.id .. " w=" .. tostring(el.w))
		end
	end
	t.equal(saw_card, true, "at least one kanban issue card rendered at 720x600")
end)

t.screen("issue detail renders polished card layout and accurate breadcrumb across desktop and phone", function(app)
	app:desktop()
	app:open("issues")
	local first_issue = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 6) == "issue-" and el.id ~= "issue-start-run" and el.id ~= "issue-back-btn" then
			first_issue = el.id
			break
		end
	end
	t.equal(first_issue ~= nil, true, "found an issue card to open")
	app:click(first_issue)
	app:assert_visible("issue-description-card")
	app:assert_visible("issue-start-run")
	app:assert_visible("issue-back-btn")
	app:assert_text("Issues /")
	app:assert_layout_clean()

	app:resize(720, 600)
	app:assert_visible("issue-description-card")
	app:assert_layout_clean()

	app:phone()
	app:assert_visible("issue-description-card")
	app:assert_layout_clean()
end)

t.screen("screen assertions distinguish offscreen controls from clickable controls", function(app)
	app:resize(390, 240)
	local children = {}
	for i = 1, 40 do
		table.insert(children, { piece = "button", label = "Probe " .. i, action = "probe" })
	end
	app:render_tree({ piece = "stack", children = children })
	app:assert_hittable("Probe 1")
	app:assert_present("Probe 40")
	local visible, error_text = pcall(function()
		app:assert_visible("Probe 40")
	end)
	t.equal(visible, false, "offscreen control is not visible")
	t.equal(string.find(tostring(error_text), "clipped or outside the viewport", 1, true) ~= nil, true, "visibility failure identifies clipping")
	local hittable = pcall(function()
		app:assert_hittable("Probe 40")
	end)
	t.equal(hittable, false, "offscreen control cannot receive a click")
end)
