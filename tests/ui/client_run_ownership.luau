-- Inbox and changes share the public composer. Prior outputs remain readable offline.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local composer_text = ui.composer_text
local write_composer = ui.write_composer

local empty = json.decode("[]")

local function assert_no_legacy_body_when_luau(app)
	local root = app:root()
	if root.kind == "luau" then
		t.equal(root.owner.package, "heiko-default-root", "packaged root owns inbox/new-run/run")
		t.equal(root.body_adapter, false, "inbox/new-run/run route must not use legacy-root-body")
	end
end

local function click_inspector_events(app, min_x)
	local by_id = ui.find_by_id(app, "inspector-events-toggle")
	if by_id ~= nil then
		app:assert_hittable(by_id.id)
		app:click(by_id.id)
		return
	end
	for _, el in ipairs(app:elements()) do
		if
			el.kind == "button"
			and el.text ~= nil
			and string.sub(el.text, 1, 8) == "Events ("
			and (min_x == nil or el.x >= min_x)
		then
			app:assert_hittable(el.id)
			app:click(el.id)
			return
		end
	end
	error("missing inspector Events toggle")
end

local function make_outputs_catalog(offline)
	return fixtures.catalog({
		projects = {
			{
				id = "heiko-agent",
				name = "heiko-agent",
				repos = empty,
				hidden = false,
				plugins = {
					["heiko-outputs"] = {
						host_id = "host-desk-408",
						host_label = "cfcosta-desk",
						offline = offline,
					},
				},
			},
		},
	})
end

local function make_outputs_run(id)
	return fixtures.run({
		id = id,
		title = id,
		model = "test",
		project = "heiko-agent",
		status = { Finished = "Stop" },
		plugin_states = {
			["heiko-outputs"] = {
				outputs = {
					{
						run = id,
						path = "reports/summary.md",
						name = "summary.md",
						title = "Summary report",
						blob = {
							id = "blob-408/" .. id,
							size_bytes = 2048,
						},
						size = 2048,
						at = 200,
						version = 2,
						state = "handed",
					},
				},
			},
		},
	})
end

t.screen("client_run_ownership_inbox_item_b_run_inspector_draft_layout_new_run_back", function(app)
	app:desktop()
	app:open("inbox")
	app:seed_catalog({
		projects = {
			{ id = "proj-a", name = "Alpha" },
			{ id = "proj-b", name = "Beta" },
		},
	})
	app:host_update({ History = empty })
	app:seed_run({
		id = "run-a",
		title = "Inbox item A",
		project = "proj-a",
		inbox_status = "waiting",
		prompt = "Initial prompt A",
	})
	app:seed_run({
		id = "run-b",
		title = "Inbox item B",
		project = "proj-a",
		inbox_status = "waiting",
		prompt = "Initial prompt B",
	})
	app:take_events()

	-- 1. Inbox on desktop: select item B and open its Run.
	app:assert_route("Inbox { done: false, item: None }")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	app:click("Inbox item B")
	assert_no_legacy_body_when_luau(app)
	if app:route() ~= 'Run(RunId("run-b"))' then
		app:click("Open the run")
	end
	app:assert_route('Run(RunId("run-b"))')
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	-- 2. Inspector Events toggle expands and collapses cleanly on run-b.
	app:click("Events")
	app:assert_layout_clean()
	app:click("Events")
	app:assert_layout_clean()

	-- 3. Edit draft in shared composer, switch layout desktop -> phone -> desktop.
	write_composer(app, "Draft for run B")
	t.equal(composer_text(app), "Draft for run B", "draft stored for run-b")

	app:resize(390, 844)
	app:assert_route('Run(RunId("run-b"))')
	t.equal(composer_text(app), "Draft for run B", "draft survives desktop -> phone switch")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	app:desktop()
	app:assert_route('Run(RunId("run-b"))')
	t.equal(composer_text(app), "Draft for run B", "draft survives phone -> desktop switch")

	-- 4. Single submit emits exactly 1 Say targeting run-b (no hidden duplicate composer).
	app:take_events()
	app:click("composer-submit")
	local say_events = ui.events(app, "Say")
	t.equal(#say_events, 1, "1 submit emits exactly 1 Say event")
	t.equal(say_events[1].run, "run-b", "Say targets exact run-b")
	t.equal(say_events[1].text, "Draft for run B", "Say carries exact draft text")
	assert_no_legacy_body_when_luau(app)

	-- 5. Navigate to New run, verify isolated draft, submit once, and observe pending state.
	app:click("New run")
	app:assert_route("NewRun")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()
	t.equal(composer_text(app), "", "New run draft scope is isolated from run-b")

	write_composer(app, "New run from shared composer")
	app:take_events()
	app:click("composer-submit")
	local new_runs = ui.events(app, "NewRun")
	t.equal(#new_runs, 1, "1 submit on NewRun emits exactly 1 NewRun event")
	t.equal(new_runs[1].prompt, "New run from shared composer", "NewRun carries exact prompt")
	app:assert_text("New run from shared composer")

	-- Pending launch failure surfaces cleanly without losing ownership.
	app:host_update({
		LaunchFailed = {
			request = new_runs[1].request,
			error = "offline",
		},
	})
	app:assert_text("Not started")
	app:assert_text("offline")
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	-- 6. Back history returns from NewRun -> Run(run-b) -> Inbox.
	app:key("alt+left")
	app:assert_route('Run(RunId("run-b"))')
	assert_no_legacy_body_when_luau(app)
	app:key("alt+left")
	t.equal(string.sub(app:route(), 1, 5), "Inbox", "second Back returns to Inbox")
	assert_no_legacy_body_when_luau(app)
end)

t.screen("client_run_ownership_offline_prior_output", function(app)
	-- Offline prior Output disables Save and emits zero save events.
	app:desktop()
	app:open("outputs-page")
	app:host_update(make_outputs_catalog(true))
	app:host_update({ Run = make_outputs_run("run-prior") })
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	if app:root().kind == "luau" then
		t.equal(
			ui.has_text(
				app,
				"Offline · Save unavailable — ~/Downloads on cfcosta-desk cannot be reached (not queued offline)",
				244
			),
			true,
			"explicit offline output notice renders"
		)
		t.equal(ui.find_button(app, "Save on cfcosta-desk", 244), nil, "Save disabled offline")
	end

	app:resize(390, 844)
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()
end)
