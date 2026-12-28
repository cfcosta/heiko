-- Inbox and changes share the public composer. Prior outputs remain readable offline.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local composer_text = ui.composer_text
local write_composer = ui.write_composer

local empty = json.decode("[]")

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

t.screen("client_run_ownership_inbox_item_b_run_inspector_draft_layout_new_run_back", function(app)
	app:desktop()
	app:open("inbox")
	fixtures.seed_alpha_beta(app)
	app:host_update({ History = empty })
	app:seed_run({
		id = "run-a",
		title = "Inbox item A",
		project = "personal",
		inbox_status = "waiting",
		prompt = "Initial prompt A",
	})
	app:seed_run({
		id = "run-b",
		title = "Inbox item B",
		project = "personal",
		inbox_status = "waiting",
		prompt = "Initial prompt B",
	})
	app:take_events()

	-- 1. Inbox on desktop: select item B and open its Run.
	app:assert_route("Inbox { done: false, item: None }")
	ui.assert_default_root(app)
	app:assert_layout_clean()

	app:click("Inbox item B")
	ui.assert_default_root(app)
	if app:route() ~= 'Run(RunId("run-b"))' then
		app:click("Open the run")
	end
	app:assert_route('Run(RunId("run-b"))')
	ui.assert_default_root(app)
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
	ui.assert_default_root(app)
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
	ui.assert_default_root(app)

	-- 5. Navigate to New run, verify isolated draft, submit once, and observe pending state.
	app:click("New run")
	app:assert_route("NewRun")
	ui.assert_default_root(app)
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
	ui.assert_default_root(app)
	app:assert_layout_clean()

	-- 6. Back history returns from NewRun -> Run(run-b) -> Inbox.
	app:key("alt+left")
	app:assert_route('Run(RunId("run-b"))')
	ui.assert_default_root(app)
	app:key("alt+left")
	t.equal(string.sub(app:route(), 1, 5), "Inbox", "second Back returns to Inbox")
	ui.assert_default_root(app)
end)

t.screen("client_run_ownership_offline_prior_output", function(app)
	app:desktop()
	app:open("outputs-page")
	app:host_update(fixtures.owner_catalog({ fixtures.outputs_owner({
		host_id = "host-desk-408",
		host_label = "cfcosta-desk",
		stale = true,
	}) }))
	local output = {
		run = "run-prior",
		path = "reports/summary.md",
		name = "summary.md",
		title = "Summary report",
		blob = { id = "blob-408/run-prior", size_bytes = 2048 },
		size = 2048,
		at = 200,
		version = 2,
		state = "handed",
	}
	app:host_update({ Run = fixtures.outputs_run(output.run, "personal", { output }) })
	ui.assert_default_root(app)
	app:take_events()
	for _, width in ipairs({ 1440, 390 }) do
		app:resize(width, 844)
		app:assert_layout_clean()
		ui.assert_button_hittable(app, "Summary report")
		ui.assert_button_absent(app, "Save on cfcosta-desk")
		app:assert_text("Offline · showing cached outputs")
		app:assert_text("Offline · Save unavailable — ~/Downloads on cfcosta-desk cannot be reached (not queued offline)")
	end
	t.equal(#ui.events(app, "PluginAct"), 0, "no save is queued")
end)
