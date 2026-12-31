-- Session identity, owner isolation and scroll restoration on Conversations.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local conversation_buttons = ui.find_buttons
local click_button, find_button, has_text, require_client_root =
	ui.click_button, ui.find_button, ui.has_text, ui.assert_default_root

local function seed_owners_and_runs(app)
	fixtures.seed_alpha_beta(app)
	t.equal(app:active_owner(), "agent-0199b283-f06a-722b-8c75-476700ee1000", "catalog order does not select the workspace")
	app:host_update({ History = json.decode("[]") })
	app:seed_run({
		id = "hist-alpha-1",
		title = "Repeated title",
		owner = "agent-0199b283-f06a-722b-8c75-476700ee1000",
		checkout = "alpha-repo",
		status = "done",
	})
	app:seed_run({
		id = "hist-alpha-2",
		title = "Repeated title",
		owner = "agent-0199b283-f06a-722b-8c75-476700ee1000",
		checkout = "alpha-repo",
		status = "done",
	})
	app:seed_run({
		id = "hist-beta-1",
		title = "Beta-only run",
		owner = fixtures.scope("beta"),
		checkout = "beta-repo",
		status = "done",
	})
	app:take_events()
end

t.screen("client_conversations desktop opens exact repeated-title run and preserves selection through Back", function(app)
	app:desktop()
	app:open("client-home")
	seed_owners_and_runs(app)

	click_button(app, "Conversations")
	require_client_root(app, "Conversations")
	t.equal(has_text(app, "Conversations", 244), true, "Conversations heading renders")
	t.equal(has_text(app, "Beta-only run", 244), false, "other workspace run is excluded")
	app:assert_layout_clean()
	ui.quiet(app)

	-- Two runs share the same display title; click the second one and verify exact run ID opens.
	local repeated = conversation_buttons(app, "Repeated title", 244)
	t.equal(#repeated, 2, "both repeated-title rows render in Conversations")
	assert(repeated[1].id ~= repeated[2].id, "distinct button keys for repeated titles")
	app:assert_hittable(repeated[2].id)
	app:click(repeated[2].id)

	-- Incoming sessions are listed newest first. The second is alpha-1.
	app:assert_route('Run(RunId("hist-alpha-1"))')
	ui.quiet(app)

	-- Navigate Back via shortcut and confirm we return to Conversations with clean layout.
	app:key("alt+left")
	app:assert_route("Conversations")
	require_client_root(app, "Conversations")
	t.equal(has_text(app, "Repeated title", 244), true, "selected run remains visible after Back")
	app:assert_layout_clean()
	ui.quiet(app)
end)

t.screen("client_conversations phone opens conversations from Chats and returns through Back", function(app)
	app:phone()
	app:open("client-home")
	seed_owners_and_runs(app)

	click_button(app, "Chats")
	require_client_root(app, "Conversations")
	t.equal(has_text(app, "Beta-only run"), false, "phone Conversations scopes to active workspace")
	app:assert_layout_clean()
	ui.quiet(app)

	local repeated = conversation_buttons(app, "Repeated title", nil)
	t.equal(#repeated, 2, "phone renders both repeated-title rows")
	app:assert_hittable(repeated[2].id)
	app:click(repeated[2].id)

	-- Incoming sessions are listed newest first. The second is alpha-1.
	app:assert_route('Run(RunId("hist-alpha-1"))')
	ui.quiet(app)

	click_button(app, "Back")
	require_client_root(app, "Conversations")
	t.equal(has_text(app, "Repeated title"), true, "selected run remains visible after phone Back")
	app:assert_layout_clean()
	ui.quiet(app)
end)

t.screen("client_conversations renders empty state when scoped owner has no runs", function(app)
	app:desktop()
	app:open("client-home")
	app:seed_catalog({
		owners = fixtures.owners({
			{ id = "agent-0199b283-f06a-722b-8c75-476700ee1000", name = "ceo" },
			{ id = fixtures.scope("gamma"), name = "Empty" },
		}),
	})
	click_button(app, "Empty")
	t.equal(app:active_owner(), fixtures.scope("gamma"))
	app:take_events()

	click_button(app, "Conversations")
	require_client_root(app, "Conversations")
	t.equal(has_text(app, "No conversations yet", 244), true, "empty state copy renders")
	app:assert_layout_clean()
	ui.quiet(app)
end)

t.screen("client_conversations opens directly on bundled client root", function(app)
	app:desktop()
	app:open("conversations")
	require_client_root(app, "Conversations")
	assert(find_button(app, "Conversations") ~= nil or has_text(app, "Conversations"), "Conversations renders")
	app:assert_layout_clean()
end)

t.screen("Back keeps the session visible after history grows past a full viewport", function(app)
	app:desktop()
	app:open("client-home")
	seed_owners_and_runs(app)
	local function add(n)
		app:seed_run({
			id = "hist-extra-" .. n,
			title = "Follow-up " .. n,
			owner = "agent-0199b283-f06a-722b-8c75-476700ee1000",
			status = "done",
		})
	end
	add(0)
	click_button(app, "Conversations")
	click_button(app, "Follow-up 0", 244)
	app:assert_route('Run(RunId("hist-extra-0"))')
	for n = 1, 41 do
		add(n)
	end
	app:key("alt+left")
	app:assert_route("Conversations")
	local selected = assert(find_button(app, "Follow-up 0", 244), "lost the selected history row")
	app:assert_hittable(selected.id)
	app:click(selected.id)
	app:assert_route('Run(RunId("hist-extra-0"))')
end)
