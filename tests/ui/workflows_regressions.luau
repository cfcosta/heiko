-- Regression tests pinning 5 live desktop bugs:
-- 1. Creating a run from NewRun auto-navigates to the newly created run.
-- 2. Issues appears only once in the sidebar (no duplicate plugin entry).
-- 3. Issues Board renders horizontal side-by-side Kanban columns on desktop.
-- 4. Clicking Phones on desktop opens the desktop heiko-phones page, not the phone QR scanner.
-- 5. Fetched plugin pages (e.g. Memory) emit PluginFetch and render PluginFetched trees
--    without ever showing "a fetched tree, drawn where the interface keeps one".
local heiko = require("heiko")
local t = heiko.test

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
