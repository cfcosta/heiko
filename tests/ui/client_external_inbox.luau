-- Gate #420: Prove an external plugin can regroup the real Inbox by kind,
-- render a separate detail preview, preserve drafts and Back history, and
-- reply without the bundled Inbox list or preview mounts.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local click_button = ui.click_button

local PROVIDER_PATH = "examples/external-client/provider"
local CLIENT_PATH = "examples/external-client/client"
local PROVIDER_NAME = "external-checklist-provider"
local ORIGINAL_CLIENT_NAME = "external-workspace-client"
local FRESH_CLIENT_ID = "external-inbox-regroup-420"

local empty = json.decode("[]")

local function find_composer_input(app)
	return ui.find_by_id(app, "composer-input") or ui.find_by_id(app, "client-composer-slot")
end

local function composer_text(app)
	return assert(find_composer_input(app), "missing composer input").text
end

local function click_composer_input(app)
	local input = assert(find_composer_input(app), "missing composer input")
	app:click(input.id)
end

local function say_events(events)
	local out = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.Say ~= nil then
			table.insert(out, ev.Say)
		end
	end
	return out
end

local function has_new_run(events)
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.NewRun ~= nil then
			return true
		end
	end
	return false
end

local function make_waiting_run(id, title, project, forecast, prompt)
	return {
		id = id,
		title = title,
		agent = "coder",
		model = "gpt-6-luna",
		project = project,
		status = { Finished = "Stop" },
		turn = 1,
		items = { { User = prompt } },
		plan = empty,
		limits = { elapsed = { secs = 0, nanos = 0 } },
		usage = { tokens = 0, cost = 0, plugin_cost = 0 },
		context = { used = 0 },
		plugins = empty,
		children = empty,
		origin = "Root",
		started = "just now",
		log = empty,
		cost_before = 0,
		forecast = forecast,
	}
end

local function find_inbox_button(app, label, min_y)
	local threshold = min_y or 28
	for _, el in ipairs(app:elements()) do
		if
			el.kind == "button"
			and el.text == label
			and el.y >= threshold
		then
			return el
		end
	end
	return nil
end

local function click_inbox_row(app, label, min_y)
	local btn = assert(
		find_inbox_button(app, label, min_y),
		"missing external Inbox row " .. label
	)
	app:assert_hittable(btn.id)
	app:click(btn.id)
	return btn
end

local function find_group_heading_y(app, heading)
	for _, el in ipairs(app:elements()) do
		if el.text == heading then
			return el.y
		end
	end
	return nil
end

local function install_fresh_external_inbox(app)
	local init = app:external_package("init", { project = "garden" })
	t.equal(init.ok, true, "disposable home initialized")

	local provider = app:external_package("install", {
		path = PROVIDER_PATH,
		approve = true,
	})
	t.equal(provider.ok, true, "provider installs cleanly: " .. tostring(provider.error))
	t.equal(provider.name, PROVIDER_NAME)
	t.equal(provider.standing, "active")

	-- Stage the sample client unapproved under its original name, then rewrite
	-- heiko.toml to a fresh package ID never registered at build time and
	-- approve only the fresh package ID.
	local staged = app:external_package("install", {
		path = CLIENT_PATH,
		copy_as = "fresh-inbox-420",
		approve = false,
	})
	t.equal(staged.ok, true, "sample staged cleanly: " .. tostring(staged.error))
	t.equal(staged.installed, false, "original sample ID must not mount")

	local fresh = app:external_package("edit_file", {
		package = ORIGINAL_CLIENT_NAME,
		file = "heiko.toml",
		find = 'name = "' .. ORIGINAL_CLIENT_NAME .. '"',
		replace = 'name = "' .. FRESH_CLIENT_ID .. '"',
		approve = true,
	})
	t.equal(fresh.ok, true, "fresh external client installs cleanly: " .. tostring(fresh.error))
	t.equal(fresh.name, FRESH_CLIENT_ID)
	t.equal(fresh.standing, "active")
	t.equal(fresh.installed, true)
	assert(type(fresh.digest) == "string" and #fresh.digest == 64, "expected 64-hex bundle digest")

	-- Switch active root away from bundled heiko-default-root to the fresh external package,
	-- disabling bundled Inbox list & preview mounts.
	app:click("desktop-layout-settings")
	click_button(app, "Use root")
	app:click("desktop-layout-settings")

	local root = app:root()
	t.equal(root.kind, "luau")
	t.equal(root.owner.package, FRESH_CLIENT_ID)
	assert(root.owner.package ~= "heiko-default-root", "bundled root must not own Inbox")
	t.equal(root.body_adapter, false, "external Inbox must not fall back to legacy body adapter")
	t.equal(root.digest, fresh.digest)
	return fresh.digest
end

local function seed_three_groups(app)
	app:seed_catalog({
		projects = {
			{ id = "garden", name = "Garden" },
		},
	})
	app:host_update({ History = empty })
	app:seed_run({
		id = "run-a",
		title = "Run A active",
		project = "garden",
		inbox_status = "waiting",
		prompt = "run A question",
	})
	app:host_update({
		Run = make_waiting_run(
			"run-b",
			"Run B target",
			"garden",
			{ changes = 2, conflicts = empty },
			"run B question"
		),
	})
	app:host_update({
		Run = make_waiting_run(
			"run-c",
			"Run C other",
			"garden",
			{ changes = 1, conflicts = empty },
			"run C question"
		),
	})
end

t.screen(
	"client_external_inbox regroups waiting items, toggles collapse, preserves draft across reorder and layout switch, and replies on desktop and phone",
	function(app)
		app:desktop()
		seed_three_groups(app)
		app:open("client-inbox")
		local digest = install_fresh_external_inbox(app)

		-- Reference model expectations (independent of bundled & external roots).
		local expected = {
			target_run = "run-b",
			desktop_route = 'Inbox { done: false, item: Some("inbox-run-b") }',
			desktop_draft = "reply for B α",
			phone_draft = "phone reply B β",
			say_count = 1,
		}

		-- 1. Open run A first so last_open_run is A, distinct from previewed B.
		click_button(app, "Run A active")
		app:assert_route('Run(RunId("run-a"))')

		-- Return to Inbox via external root navigation.
		click_button(app, "Inbox")
		app:assert_route("Inbox { done: false, item: None }")
		t.equal(app:root().owner.package, FRESH_CLIENT_ID)
		t.equal(app:root().body_adapter, false)
		app:assert_text("External Workspace")
		app:assert_text("Group: Conflicts (1)")
		app:assert_text("Group: Ready to land (2)")
		app:assert_text("External detail")

		-- 2. Toggle local grouping collapse control without emitting host events.
		app:take_events()
		click_button(app, "Collapse Conflicts")
		app:assert_text("Collapsed: Conflicts (1)")
		assert(find_inbox_button(app, "Expand Conflicts", 0) ~= nil, "missing Expand Conflicts button")
		app:assert_text("Group: Ready to land (2)")
		t.equal(#app:take_events(), 0, "collapsing a local group must emit no host events")

		click_button(app, "Expand Conflicts")
		app:assert_text("Group: Conflicts (1)")
		t.equal(#app:take_events(), 0, "expanding a local group must emit no host events")

		-- 3. Select B in the Ready to land group, verify separate detail view and draft isolation.
		click_inbox_row(app, "Run B target")
		app:assert_route(expected.desktop_route)
		app:assert_text("External detail")
		app:assert_text("run B question")

		click_composer_input(app)
		app:type(expected.desktop_draft)
		t.equal(composer_text(app), expected.desktop_draft)

		-- 4. Reorder the waiting list by inserting a newer waiting item at the top;
		--    B must stay selected with its exact draft preserved.
		app:seed_run({
			id = "run-d",
			title = "Run D newer",
			project = "garden",
			inbox_status = "waiting",
			prompt = "run D question",
		})
		app:assert_text("Group: Conflicts (2)")
		app:assert_route(expected.desktop_route)
		app:assert_text("run B question")
		t.equal(composer_text(app), expected.desktop_draft)

		-- 5. Switch layout width (narrow desktop -> wide desktop) and confirm owner,
		--    digest, route, and draft survive unchanged.
		app:resize(720, 900)
		t.equal(app:root().owner.package, FRESH_CLIENT_ID)
		t.equal(app:root().digest, digest)
		app:assert_route(expected.desktop_route)
		t.equal(composer_text(app), expected.desktop_draft)

		app:resize(1440, 900)
		t.equal(app:root().owner.package, FRESH_CLIENT_ID)
		t.equal(app:root().digest, digest)
		t.equal(composer_text(app), expected.desktop_draft)

		-- 6. Send reply from the external preview and compare to reference model:
		--    exactly 1 Say host effect targeting run-b, never run-a or NewRun.
		app:take_events()
		click_button(app, "Send")
		local desktop_events = app:take_events()
		local desktop_says = say_events(desktop_events)
		t.equal(#desktop_says, expected.say_count, "desktop reply emits exactly one Say host effect")
		t.equal(desktop_says[1].run, expected.target_run, "desktop reply targets B, never last open run A")
		t.equal(desktop_says[1].text, expected.desktop_draft, "desktop reply sends B's exact draft")
		t.equal(has_new_run(desktop_events), false, "Inbox preview reply never emits NewRun")

		-- Back returns to the prior Inbox route in history.
		click_button(app, "Back")
		app:assert_route("Inbox { done: false, item: None }")

		-- 7. Phone width (390x844): verify owner, local collapse toggle, separate
		--    detail view via Preview, reply target, and Back history.
		app:resize(390, 844)
		t.equal(app:root().owner.package, FRESH_CLIENT_ID)
		t.equal(app:root().body_adapter, false)
		t.equal(app:root().digest, digest)
		app:assert_text("Group: Conflicts (2)")
		app:assert_text("Group: Ready to land (2)")

		app:take_events()
		click_button(app, "Collapse Conflicts")
		app:assert_text("Collapsed: Conflicts (2)")
		click_button(app, "Expand Conflicts")
		t.equal(#app:take_events(), 0, "phone group collapse/expand emits no host events")

		local run_b_y = assert(find_group_heading_y(app, "Run B target"), "missing Run B target row")
		local preview_btn = assert(
			find_inbox_button(app, "Preview", run_b_y),
			"missing phone Preview button for Ready to land item B"
		)
		app:assert_hittable(preview_btn.id)
		app:click(preview_btn.id)
		app:assert_route(expected.desktop_route)
		app:assert_text("External detail")
		app:assert_text("run B question")

		click_composer_input(app)
		app:type(expected.phone_draft)
		t.equal(composer_text(app), expected.phone_draft)

		app:take_events()
		click_button(app, "Send")
		local phone_events = app:take_events()
		local phone_says = say_events(phone_events)
		t.equal(#phone_says, expected.say_count, "phone reply emits exactly one Say host effect")
		t.equal(phone_says[1].run, expected.target_run, "phone reply targets B, never A")
		t.equal(phone_says[1].text, expected.phone_draft, "phone reply sends B's exact draft")
		t.equal(has_new_run(phone_events), false, "phone preview reply never emits NewRun")

		click_button(app, "Back")
		app:assert_route("Inbox { done: false, item: None }")
		t.equal(app:root().digest, digest, "bundle digest unchanged across desktop and phone run")
	end
)

t.screen(
	"client_external_inbox isolates identical labels across groups and refuses to misdirect reply after collapse, reorder, or removal",
	function(app)
		app:desktop()
		app:seed_catalog({
			projects = {
				{ id = "garden", name = "Garden" },
			},
		})
		app:host_update({ History = empty })
		app:seed_run({
			id = "run-a",
			title = "Shared waiting title",
			project = "garden",
			inbox_status = "waiting",
			prompt = "conflict body A",
		})
		app:host_update({
			Run = make_waiting_run(
				"run-b",
				"Shared waiting title",
				"garden",
				{ changes = 2, conflicts = empty },
				"ready body B"
			),
		})
		app:open("client-inbox")
		install_fresh_external_inbox(app)

		app:assert_text("Group: Conflicts (1)")
		app:assert_text("Group: Ready to land (1)")

		-- Select B specifically from the Ready to land group despite identical label to A.
		local ready_y = assert(find_group_heading_y(app, "Group: Ready to land (1)"), "missing Ready to land heading")
		click_inbox_row(app, "Shared waiting title", ready_y)
		app:assert_route('Inbox { done: false, item: Some("inbox-run-b") }')
		app:assert_text("ready body B")
		ui.assert_not_text(app, "conflict body A")

		-- Collapse Conflicts and expand back, then reorder by adding another identical-label
		-- row in Conflicts; B must stay selected.
		app:take_events()
		click_button(app, "Collapse Conflicts")
		app:assert_text("Collapsed: Conflicts (1)")
		click_button(app, "Expand Conflicts")
		t.equal(#app:take_events(), 0)

		app:seed_run({
			id = "run-c",
			title = "Shared waiting title",
			project = "garden",
			inbox_status = "waiting",
			prompt = "conflict body C",
		})
		app:assert_text("Group: Conflicts (2)")
		app:assert_route('Inbox { done: false, item: Some("inbox-run-b") }')
		app:assert_text("ready body B")

		click_composer_input(app)
		app:type("only for B")
		t.equal(composer_text(app), "only for B")

		-- Remove B between render and dispatch: preview clears, Send is unavailable,
		-- and neither A nor C receives the reply.
		app:take_events()
		app:seed_catalog({
			projects = {
				{ id = "garden", name = "Garden" },
			},
			closed_runs = { "run-b" },
		})
		app:assert_route('Inbox { done: false, item: Some("inbox-run-b") }')
		app:assert_text("Select an item to preview.")
		t.equal(find_inbox_button(app, "Send", 0), nil, "Send must not be hittable after B is removed")
		ui.assert_not_text(app, "conflict body A")
		ui.assert_not_text(app, "conflict body C")
		t.equal(#say_events(app:take_events()), 0, "removing B must never redirect a reply to another item")
	end
)

t.screen(
	"client_external_inbox detects bundled root swap even when Inbox labels match",
	function(app)
		app:desktop()
		seed_three_groups(app)
		app:open("client-inbox")
		install_fresh_external_inbox(app)

		t.equal(app:root().owner.package, FRESH_CLIENT_ID)
		app:assert_text("External detail")
		app:assert_text("Group: Conflicts (1)")

		-- Swapping in the bundled Inbox root renders matching Waiting/Done/Send labels
		-- but changes the verified owner away from the external package.
		app:reset()
		app:desktop()
		seed_three_groups(app)
		app:open("client-inbox")
		local swapped = app:root()
		t.equal(swapped.owner.package, "heiko-default-root")
		assert(swapped.owner.package ~= FRESH_CLIENT_ID, "bundled swap must be distinguishable from external owner")
		ui.assert_not_text(app, "External detail")
	end
)
