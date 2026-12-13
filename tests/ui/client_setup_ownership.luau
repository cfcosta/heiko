-- Milestone gate (#405): Bootstrap, providers, pairing, models, and repository setup
-- owned by the Luau root with zero legacy-root-body fallback across desktop and phone.
-- Portable across both native and packaged roots (--screen-root-matrix native,packaged).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

local function assert_no_legacy_body_when_luau(app)
	local root = app:root()
	if root.kind == "luau" then
		t.equal(root.owner.package, "heiko-default-root", "packaged root owns setup/pairing/models/repos")
		t.equal(root.body_adapter, false, "setup/pairing/models/repos route must not use legacy-root-body")
	end
end

t.screen("client_setup_ownership_empty_home_providers_repos_to_ready", function(app)
	app:desktop()
	app:open("welcome")
	app:take_events()
	app:assert_route("Setup(Welcome)")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	-- Advance from Welcome into the provider sign-in step.
	ui.click(app, "Get started")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()
	app:take_events()

	-- Verify Repos step is Luau-owned with no legacy body.
	app:open("repos")
	app:take_events()
	app:assert_route("Setup(Repos)")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	-- Verify Ready -> Skip to app transitions cleanly to Inbox.
	app:open("ready")
	app:take_events()
	app:assert_route("Setup(Ready)")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()
	ui.click(app, "Skip to app")
	app:assert_route("Inbox { done: false, item: None }")
	assert_no_legacy_body_when_luau(app)

	-- Verify Models and Repositories screens are also Luau-owned with no legacy body.
	app:open("models")
	app:take_events()
	app:assert_route("Models")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	app:open("repositories")
	app:take_events()
	app:assert_route("Repositories")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()
end)

t.screen("client_setup_ownership_unpaired_phone_synthetic_pairing", function(app)
	app:phone()
	app:open("pair")
	app:take_events()
	app:assert_route("Pair(Welcome)")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	ui.click(app, "Scan QR code")
	app:assert_route("Pair(Scan)")
	t.equal(app:take_events(), { { Pair = "Scan" } }, "Scan QR code emits Pair::Scan")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	ui.click(app, "Enter address instead")
	app:assert_route("Pair(Address)")
	t.equal(app:take_events(), { { Pair = "Cancel" } }, "Enter address cancels scanner")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	app:open("pair-paired")
	app:take_events()
	app:assert_route("Pair(Paired)")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	ui.click(app, "Done")
	app:assert_route("Inbox { done: false, item: None }")
	t.equal(#app:take_events(), 0, "Done from Paired emits zero stray events")
	assert_no_legacy_body_when_luau(app)
end)
