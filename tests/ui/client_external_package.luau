-- End-to-end proof that a clean external package can replace the root,
-- decorate the composer, contribute run status, bind a shortcut, and mount
-- a custom checklist page through the real approved installer (#397).
local heiko = require("heiko")
local t = heiko.test

local PROVIDER_PATH = "examples/external-client/provider"
local CLIENT_PATH = "examples/external-client/client"
local PROVIDER_NAME = "external-checklist-provider"
local CLIENT_NAME = "external-workspace-client"

local function find_element(app, predicate)
	for _, el in ipairs(app:elements()) do
		if predicate(el) then
			return el
		end
	end
	return nil
end

local function click_button(app, label)
	local btn = find_element(app, function(el)
		return el.kind == "button" and el.text == label
	end)
	assert(btn ~= nil, "missing button " .. label)
	app:assert_hittable(btn.id)
	app:click(btn.id)
end

local function composer_text(app)
	local input = find_element(app, function(el)
		return el.id == "composer-input"
	end)
	assert(input ~= nil, "missing composer-input")
	return input.text
end

local function ensure_layouts_open(app)
	local toggle = find_element(app, function(el)
		return el.id == "desktop-layout-settings"
	end)
	assert(toggle ~= nil, "missing desktop-layout-settings")
	if toggle.text == "Desktop layouts" then
		app:click("desktop-layout-settings")
	end
end

local function ensure_layouts_closed(app)
	local toggle = find_element(app, function(el)
		return el.id == "desktop-layout-settings"
	end)
	if toggle ~= nil and toggle.text == "Close layouts" then
		app:click("desktop-layout-settings")
	end
end

local function list_contains(list, target)
	for _, item in ipairs(list) do
		if item == target then
			return true
		end
	end
	return false
end

local function setup_workspace(app)
	app:desktop()
	app:seed_catalog({
		projects = {
			{ id = "garden", name = "Garden" },
		},
	})
	app:host_update({ History = json.decode("[]") })
	app:seed_run({
		id = "run-1",
		title = "Fix billing",
		project = "garden",
		inbox_status = "waiting",
		prompt = "Check invoice queue",
	})
	app:open("client-inbox")
	local init = app:external_package("init", { project = "garden" })
	t.equal(init.ok, true, "disposable home initialized")
end

t.screen(
	"client_external_package replaces root, decorates composer, runs checklist, compares bundled route, and reflects helper edits",
	function(app)
		setup_workspace(app)

		-- Install real provider and real external client package in the disposable home.
		local provider = app:external_package("install", {
			path = PROVIDER_PATH,
			approve = true,
		})
		t.equal(provider.ok, true, "provider installs cleanly: " .. tostring(provider.error))
		t.equal(provider.name, PROVIDER_NAME)
		t.equal(provider.standing, "active")

		local client = app:external_package("install", {
			path = CLIENT_PATH,
			approve = true,
		})
		t.equal(client.ok, true, "external client installs cleanly: " .. tostring(client.error))
		t.equal(client.name, CLIENT_NAME)
		t.equal(client.standing, "active")
		t.equal(client.installed, true)
		local initial_digest = client.digest
		assert(type(initial_digest) == "string" and #initial_digest == 64, "expected 64-hex bundle digest")

		-- Seed real SQLite rows served by external-checklist-provider.
		app:external_package("seed_store", {
			provider = PROVIDER_NAME,
			project = "garden",
			records = {
				["task/mail"] = { id = "mail", revision = "r1", title = "Mail", done = false },
				["task/invoice"] = { id = "invoice", revision = "r2", title = "Invoice", done = false },
			},
		})

		-- 1. Bundled route baseline: navigate to run, type draft, open custom page,
		--    submit one checklist action, verify stored row, and return.
		t.equal(app:root().kind, "luau")
		t.equal(app:root().owner.package, "heiko-default-root")
		assert(not app:root().body_adapter, "bundled root must not use legacy adapter")

		click_button(app, "Fix billing")
		local bundled_run_route = app:route()
		t.equal(bundled_run_route, 'Run(RunId("run-1"))')

		app:click("composer-input")
		app:type("Ship checklist α")
		t.equal(composer_text(app), "Ship checklist α")

		click_button(app, "Checklist")
		local bundled_page_route = app:route()
		assert(bundled_page_route:find(CLIENT_NAME, 1, true), "bundled route opened custom page")
		assert(bundled_page_route:find('"tasks"', 1, true), "bundled route targets tasks page")

		local read_pump = app:external_package("pump")
		assert(read_pump.reads >= 1, "checklist page read pumped")
		app:assert_text("Finish Mail")
		app:assert_text("Finish Invoice")

		click_button(app, "Finish Mail")
		local submit_pump = app:external_package("pump")
		t.equal(#submit_pump.submissions, 1, "one checklist submission on bundled route")
		t.equal(submit_pump.submissions[1].target, "mail")
		t.equal(submit_pump.submissions[1].status, "applied")
		app:assert_text("Completed Mail")

		local stored_mail = app:external_package("read_store", {
			provider = PROVIDER_NAME,
			project = "garden",
			key = "task/mail",
		})
		t.equal(stored_mail.id, "mail")
		t.equal(stored_mail.title, "Mail")
		t.equal(stored_mail.done, true)

		-- Return to the run on the bundled route and confirm surviving draft.
		click_button(app, "Fix billing")
		t.equal(app:route(), bundled_run_route)
		t.equal(composer_text(app), "Ship checklist α")

		-- 2. Switch layout through the real desktop layout controls to the external
		--    package's root AND composer wrapper.
		app:click("desktop-layout-settings")
		click_button(app, "Use root")
		click_button(app, "Use composer")
		app:click("desktop-layout-settings")

		local ext_root = app:root()
		t.equal(ext_root.kind, "luau")
		t.equal(ext_root.owner.package, CLIENT_NAME)
		t.equal(ext_root.digest, initial_digest)

		local ext_composer = app:external_package("composer_owner")
		assert(ext_composer ~= nil, "external composer wrapper must be active")
		t.equal(ext_composer.package, CLIENT_NAME)

		-- Verify external root banner, run status contribution, composer wrapper,
		-- and exact surviving draft across the layout switch.
		app:assert_text("External Workspace")
		app:assert_text("External status")
		app:assert_text("External composer: review before sending")
		t.equal(composer_text(app), "Ship checklist α")

		-- Type in the decorated composer and verify exact draft text.
		app:click("composer-input")
		app:type(" β")
		t.equal(composer_text(app), "Ship checklist α β")

		-- Defocus the text field so the root shortcut fires cleanly, then open
		-- the custom checklist page via the declarative shortcut `mod+shift+k`.
		app:key("escape")
		app:key("mod+shift+k")
		local external_page_route = app:route()
		t.equal(
			external_page_route,
			bundled_page_route,
			"external shortcut navigates to exact same semantic page destination as bundled route"
		)
		assert(not app:root().body_adapter, "external custom page must render directly without legacy adapter")

		local ext_read = app:external_package("pump")
		assert(ext_read.reads >= 1, "external checklist page read pumped")
		app:assert_text("Completed Mail")
		app:assert_text("Finish Invoice")

		-- Submit one checklist action from the external root and compare stored row.
		click_button(app, "Finish Invoice")
		local ext_submit = app:external_package("pump")
		t.equal(#ext_submit.submissions, 1, "one checklist submission on external route")
		t.equal(ext_submit.submissions[1].target, "invoice")
		t.equal(ext_submit.submissions[1].status, "applied")
		app:assert_text("Completed Invoice")

		local stored_invoice = app:external_package("read_store", {
			provider = PROVIDER_NAME,
			project = "garden",
			key = "task/invoice",
		})
		t.equal(stored_invoice.id, "invoice")
		t.equal(stored_invoice.title, "Invoice")
		t.equal(stored_invoice.done, true)
		t.equal(stored_invoice.done, stored_mail.done, "stored row state matches bundled route outcome")

		-- Return to the run via the external root's Back button and compare route + draft.
		click_button(app, "Back")
		t.equal(app:route(), bundled_run_route, "external Back returns to exact same semantic run route")
		t.equal(composer_text(app), "Ship checklist α β", "draft survives round-trip through custom page")

		-- 3. Edit ONLY `src/helper.luau` and reinstall using the exact same binary;
		--    verify a visible change in both the root banner and composer hint.
		local edited = app:external_package("edit_file", {
			package = CLIENT_NAME,
			file = "src/helper.luau",
			find = "External Workspace",
			replace = "External Workspace v2",
			approve = true,
		})
		t.equal(edited.ok, true, "helper edit reinstalls cleanly: " .. tostring(edited.error))
		t.equal(edited.installed, true)
		assert(edited.digest ~= initial_digest, "helper edit produces a new verified bundle digest")

		-- Re-select the updated version in desktop layouts and confirm visible change.
		ensure_layouts_open(app)
		click_button(app, "Use root")
		ensure_layouts_closed(app)
		t.equal(app:root().owner.package, CLIENT_NAME)
		t.equal(app:root().digest, edited.digest)
		app:assert_text("External Workspace v2")
	end
)

t.screen(
	"client_external_package blocks removed grant or import with precise reason and preserves native recovery",
	function(app)
		setup_workspace(app)

		local provider = app:external_package("install", {
			path = PROVIDER_PATH,
			approve = true,
		})
		t.equal(provider.ok, true)

		-- 1. Install without approving public grants: must remain waiting, list exact
		--    missing grants, and refuse to mount or satisfy the journey.
		local unapproved = app:external_package("install", {
			path = CLIENT_PATH,
			approve = false,
		})
		t.equal(unapproved.ok, true)
		t.equal(unapproved.standing, "waiting")
		t.equal(unapproved.installed, false, "unapproved package must not be mounted as installed presentation")
		assert(
			list_contains(
				unapproved.grown,
				"read external-checklist-provider.tasks.list through external-checklist-provider"
			),
			"missing read grant must be named precisely"
		)
		assert(
			list_contains(
				unapproved.grown,
				"run external-checklist-provider.tasks.finish through external-checklist-provider"
			),
			"missing command grant must be named precisely"
		)
		-- Root stays on bundled default, never silently activating the unapproved package.
		t.equal(app:root().owner.package, "heiko-default-root")

		-- 2. Approve and activate external root + composer, then remove a declared
		--    public command import from `heiko.toml`: check/install must fail with a
		--    precise reason rather than falling back silently.
		local approved = app:external_package("install", {
			path = CLIENT_PATH,
			approve = true,
		})
		t.equal(approved.ok, true)
		t.equal(approved.installed, true)

		click_button(app, "Fix billing")
		app:click("desktop-layout-settings")
		click_button(app, "Use root")
		click_button(app, "Use composer")
		app:click("desktop-layout-settings")
		t.equal(app:root().owner.package, CLIENT_NAME)

		local missing_import = app:external_package("edit_file", {
			package = CLIENT_NAME,
			file = "heiko.toml",
			find = 'commands = ["finish"]',
			replace = "commands = []",
			approve = true,
		})
		t.equal(missing_import.ok, false, "removing a required public command import must fail check/install")
		assert(
			type(missing_import.error) == "string" and #missing_import.error > 0,
			"failure must carry a precise diagnostic reason"
		)

		-- 3. Restore manifest and revoke approved grants: package must be removed from
		--    installed presentations and native recovery must remain available.
		local restored = app:external_package("edit_file", {
			package = CLIENT_NAME,
			file = "heiko.toml",
			find = "commands = []",
			replace = 'commands = ["finish"]',
			approve = true,
		})
		t.equal(restored.ok, true)

		local revoked = app:external_package("revoke_grants", {
			package = CLIENT_NAME,
			allow = {},
		})
		t.equal(revoked.standing, "waiting")
		t.equal(revoked.installed, false, "revoked grants must remove the presentation")
		assert(#revoked.grown >= 2, "revoked grants must report the exact missing permissions")

		-- Verify native recovery remains available and leaves the native app usable.
		ensure_layouts_open(app)
		app:assert_visible("desktop-layout-revert-root")
		app:click("desktop-layout-revert-root")
		t.equal(app:root().kind, "native", "native recovery must remain available")
		app:assert_visible("nav-new-run")
	end
)
