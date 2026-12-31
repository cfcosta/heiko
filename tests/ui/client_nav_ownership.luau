local fixtures = require("fixtures")
local heiko = require("heiko")
local t = heiko.test

t.screen("client_nav_ownership_active_owner_search_resize_more", function(app)
	app:desktop()
	app:open("active")
	app:seed_catalog({
		owners = fixtures.owners({
			{ id = "agent-0199b283-f06a-722b-8c75-476700ee1000", name = "Alpha" },
			{ id = fixtures.scope("beta"), name = "Beta" },
		}),
	})
	app:host_update({ History = json.decode("[]") })
	app:seed_run({
		id = "hist-run-a",
		title = "Alpha active run",
		owner = "agent-0199b283-f06a-722b-8c75-476700ee1000",
		checkout = "alpha-repo",
		status = "running",
	})
	app:seed_run({
		id = "hist-run-b",
		title = "Beta historical run",
		owner = fixtures.scope("beta"),
		checkout = "beta-repo",
		status = "done",
	})
	app:take_events()

	-- 1. Active screen on desktop.
	t.equal(app:route(), "Active", "starts on Active")
	app:root()
	app:assert_layout_clean()

	-- 2. Switch owner to proj-b in the sidebar.
	app:click("Beta")
	t.equal(app:active_owner(), fixtures.scope("beta"), "owner switches to proj-b")
	t.equal(#app:take_events(), 0, "changing workspaces stays local")
	app:root()

	-- 3. Open Search via Ctrl+K, search for historical run in proj-b, and open it.
	app:key("ctrl+k")
	app:assert_visible("search-palette-dialog")
	app:type("Beta historical run")
	app:key("enter")
	t.equal(app:route(), 'Run(RunId("hist-run-b"))', "Search opens exact historical run")
	t.equal(app:active_owner(), fixtures.scope("beta"), "owner stays proj-b after Search")
	app:root()

	-- 4. Resize to phone and open Conversations from Chats, then Active work.
	app:resize(390, 844)
	app:take_events()
	app:click("Chats")
	t.equal(app:route(), "Conversations", "Chats navigates to conversations on phone")
	t.equal(app:active_owner(), fixtures.scope("beta"), "owner stays proj-b on phone Conversations")
	app:root()
	app:assert_layout_clean()

	app:click("More")
	app:click("Active work")
	t.equal(app:route(), "Active", "More drawer returns to Active work on phone")
	t.equal(app:active_owner(), fixtures.scope("beta"), "owner stays proj-b after returning via More")
	app:root()
	app:assert_layout_clean()
	t.equal(#app:take_events(), 0, "phone More navigation emits zero unexpected workspace events")
end)
