-- Issue detail: the shared editor, dependencies, and asking its agent.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local find_button, click_button, find_kind, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.find_kind, ui.has_text, ui.assert_default_root

local empty = json.decode("[]")

local function make_issue_owner(name, issues)
	return {
		id = fixtures.scope(name),
		name = name,
		data = {
			["heiko-issues"] = {
				issues = {
					columns = {
						{ id = "ready", title = "Ready" },
					},
					issues = issues,
					moves = empty,
					filters = empty,
					views = empty,
				},
			},
		},
	}
end

local function make_issues_catalog(owners)
	return fixtures.catalog({
		plugin_data = {
			["heiko-luau-plugins"] = {
				plugins = {
					{
						name = "heiko-issues",
						description = "Issues",
						version = "1.0.0",
						state = fixtures.active_package("heiko-issues", {source = "built_in", overridden = false}),
						tests = empty,

					},
				},
			},
		},
		owners = fixtures.owners(owners),
	})
end

local function make_issue(id, owner)
	return {
		id = id,
		title = owner .. " title " .. id,
		description = owner .. " description " .. id,
		column = "ready",
		priority = "P2",
		maker = "person",
		tags = empty,
		runs = empty,
		waits_on = empty,
		blocks = empty,
	}
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_issue_detail " .. mode .. " opens B, follows dep to A, returns and asks the agent",
		function(app)
			app[mode](app)
			app:open("client-home")
			app:open("issues-board")
			app:take_events()
			require_client_root(app)

			local min_x = mode == "desktop" and 244 or nil
			click_button(app, "List", min_x)
			app:assert_route("Issues { view: List, column: None, filters: {} }")

			-- Open issue B (is-4e99: "Document the header's log line", waits_on is-ced7).
			click_button(app, "Document the header's log line", min_x)
			require_client_root(app, 'Issue { issue: "is-4e99" }')
			app:assert_text("Document the header's log line")
			app:assert_text("Blocked by")
			app:assert_layout_clean()

			-- Follow dependency to A (is-ced7: "Log malformed headers once per run").
			app:take_events()
			click_button(app, "Log malformed headers once per run", min_x)
			require_client_root(app, 'Issue { issue: "is-ced7" }')
			app:assert_text("Log malformed headers once per run")
			app:assert_text("Blocks")
			t.equal(#app:take_events(), 0, "following dependency emits no stray workspace events")
			app:assert_layout_clean()

			-- Return to B via Blocks link.
			click_button(app, "Document the header's log line", min_x)
			require_client_root(app, 'Issue { issue: "is-4e99" }')

			-- Back returns to the originating Issues List route.
			click_button(app, "← Issues", min_x)
			require_client_root(app, "Issues { view: List, column: None, filters: {} }")
			app:assert_layout_clean()

			-- Asking writes to the agent's chat. Nothing starts until you send.
			-- An issue that waits on another is not offered.
			click_button(app, "Document the header's log line", min_x)
			t.equal(find_button(app, "Ask agent", min_x), nil)
			click_button(app, "Log malformed headers once per run", min_x)
			app:take_events()
			click_button(app, "Ask agent", min_x)
			require_client_root(app, "Home")
			t.equal(#app:take_events(), 0, "asking sends nothing by itself")
			assert(ui.has_text_substr(app, "is-ced7"), "the message names the issue")
			app:assert_layout_clean()
		end
	)
end

t.screen("client_issue_detail keeps agents with the same issue id apart and drops a removed issue", function(app)
	app:desktop()
	app:open("client-home")
	-- Issue detail in alpha vs beta with identical issue id "42" isolates owners.
	app:host_update(make_issues_catalog({
		make_issue_owner("alpha", { make_issue("42", "alpha") }),
		make_issue_owner("beta", { make_issue("42", "beta") }),
	}))
	click_button(app, "alpha")
	click_button(app, "Issues")
	click_button(app, "alpha title 42", 244)
	require_client_root(app, 'Issue { issue: "42" }')
	app:assert_text("alpha title 42")

	click_button(app, "beta")
	if app:route() ~= 'Issue { issue: "42" }' then
		click_button(app, "Issues")
		click_button(app, "beta title 42", 244)
	end
	require_client_root(app, 'Issue { issue: "42" }')
	app:assert_text("beta title 42")
	t.equal(has_text(app, "alpha title 42"), false, "owner switch with same issue id shows target local issue")

	assert(find_button(app, "Ask agent", 244) ~= nil, "the current agent can be asked about this issue")
	-- Removing the open issue hides setup and still allows Back.
	app:host_update(make_issues_catalog({
		make_issue_owner("alpha", { make_issue("42", "alpha") }),
		make_issue_owner("beta", empty),
	}))
	require_client_root(app, 'Issue { issue: "42" }')
	app:assert_text("This issue is no longer available in this workspace.")
	assert(find_button(app, "Ask agent") == nil, "removed issue cannot be sent")
	assert(find_button(app, "← Issues") ~= nil, "removed issue still allows returning to Issues")
end)

for _, mode in { "desktop", "phone" } do
	t.screen("client_issue_detail " .. mode .. " says which agent asked and what it got back", function(app)
		app:desktop()
		app:open("client-home")
		local catalog = make_issues_catalog({
			make_issue_owner("alpha", { make_issue("42", "alpha") }),
			make_issue_owner("beta", {
				make_issue("42", "beta"), make_issue("43", "beta"), make_issue("44", "beta"), make_issue("45", "beta"),
			}),
		})
		local agents = {}
		for _, name in { "alpha", "beta" } do
			table.insert(agents, {
				id = fixtures.actor(name), name = name, purpose = "Build apps",
				status = { state = "waiting" }, triggers = empty,
				used_today = 0, grant = { since = 86400, tokens = 0 }, queued = 0,
			})
		end
		local function order(title, delivery)
			return { sender = agents[1].id, recipient = agents[2].id, title = title, delivery = delivery }
		end
		local report = string.rep("Two contacts share an address. ", 40)
		catalog.Catalog.plugin_data["heiko-agents"] = {
			agents = agents,
			handoffs = {
				order("Check imports", { kind = "retrying" }),
				order("Export contacts", {
					kind = "assigned", issue = "42", answer = { kind = "proposal", summary = "Add a CSV download" },
				}),
				order("Check duplicates", {
					kind = "assigned", issue = "43", answer = { kind = "reply", summary = report },
				}),
				-- Most assignments have no answer yet.
				order("Review the contracts", { kind = "assigned", issue = "44" }),
			},
		}
		app:host_update(catalog)
		local function open(owner, issue)
			app:desktop()
			app:click(owner)
			app:click("Issues")
			app:click(owner .. " title " .. issue)
			app[mode](app)
			require_client_root(app, 'Issue { issue: "' .. issue .. '" }')
			app:assert_layout_clean()
			t.equal(find_button(app, "Handoffs"), nil)
		end

		open("beta", "42")
		app:assert_text("Asked by")
		app:assert_text("Change proposed")
		app:assert_text("Add a CSV download")
		open("beta", "43")
		app:assert_text("Answered")
		app:assert_text("Two contacts share an address.")
		open("beta", "44")
		app:assert_text("Asked by")
		app:assert_text("Waiting for an answer")
		-- The same id in the sender's own tracker is another issue.
		for _, own in { { "beta", "45" }, { "alpha", "42" } } do
			open(own[1], own[2])
			t.equal(has_text(app, "Asked by"), false, own[1] .. " " .. own[2])
		end
	end)
end

-- Whatever room the window has, and whether the agent has a chat or not,
-- the message is on show to read and send. A phone hid it once the agent
-- had any history.
for _, width in { 390, 900, 1440 } do
	for _, chat in { "none", "open", "closed" } do
		t.screen("client_issue_detail asking at " .. width .. " with chat " .. chat .. " shows the message", function(app)
			app:desktop()
			app:open("client-home")
			local catalog = make_issues_catalog({ make_issue_owner("alpha", { make_issue("42", "alpha") }) })
			catalog.Catalog.plugin_data["heiko-agents"] = {
				agents = { {
					id = fixtures.actor("alpha"), name = "alpha", purpose = "Build apps",
					status = { state = "waiting" }, triggers = empty,
					used_today = 0, grant = { since = 86400, tokens = 0 }, queued = 0,
					chat = if chat == "none" then nil else "alpha-chat",
				} },
				-- Its home is past the first request.
				handoffs = { {
					sender = fixtures.actor("alpha"), recipient = fixtures.actor("beta"), title = "Export",
					delivery = { kind = "waiting" },
				} },
			}
			if chat ~= "none" then
				local run = fixtures.live_run("alpha-chat", fixtures.scope("alpha"))
				run.items = { { User = "Earlier request" }, { Text = "Earlier answer" } }
				if chat == "closed" then run.ending = "Merged" end
				app:host_update({ Run = run })
			end
			app:host_update(catalog)
			app:click("alpha")
			app:click("Issues")
			app:click("alpha title 42")
			app:resize(width, 844)
			app:click("Ask agent")
			assert(ui.has_text_substr(app, "Please work on local issue 42"), "the message is on show")
			app:assert_layout_clean()
			app:take_events()
			app:click("Send")
			t.equal(#app:take_events() > 0, true, "and can be sent")
		end)
	end
end
