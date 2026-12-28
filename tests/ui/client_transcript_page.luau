-- Ported bounded transcript window, streaming, run switching, and opt-in boundary.
local heiko = require("heiko")
local ui = require("ui")
local fixtures = require("fixtures")
local click_button = ui.click_button
local setup_catalog = fixtures.seed_alpha
local has_text = ui.has_text
local t = heiko.test

t.screen("client_transcript_page renders windowed items, streams updates, and survives resize", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	app:seed_run({
		id = "run-alpha",
		title = "Transcript alpha",
		project = "personal",
		inbox_status = "waiting",
		prompt = "Initial alpha prompt",
	})

	click_button(app, "Transcript alpha", 244)
	click_button(app, "Open the run", 244)
	app:assert_route('Run(RunId("run-alpha"))')
	t.equal(app:root().owner.package, "heiko-default-root")
	t.equal(has_text(app, "Initial alpha prompt", 244), true, "initial transcript item renders")
	app:assert_layout_clean()

	-- Stream a new assistant delta and turn end into the current run.
	app:run_event({
		TextDelta = {
			run = "run-alpha",
			delta = "Streamed assistant reply",
		},
	})
	app:run_event({
		TurnEnd = {
			run = "run-alpha",
			turn = 1,
			usage = {
				input = 0,
				output = 0,
				cacheRead = 0,
				cacheWrite = 0,
				totalTokens = 0,
				cost = {
					input = 0,
					output = 0,
					cacheRead = 0,
					cacheWrite = 0,
					total = 0,
				},
			},
		},
	})
	t.equal(has_text(app, "Streamed assistant reply", 244), true, "streamed reply appears in transcript")
	t.equal(has_text(app, "Turn 1 ended", 244), true, "turn boundary renders")
	app:assert_layout_clean()

	-- Resize across desktop and phone viewports without layout overflow.
	app:resize(900, 640)
	t.equal(has_text(app, "Streamed assistant reply", 244), true, "streamed reply survives desktop resize")
	app:assert_layout_clean()

	app:phone()
	t.equal(has_text(app, "Streamed assistant reply"), true, "streamed reply survives phone resize")
	app:assert_layout_clean()
end)

t.screen("client_transcript_page isolates switched runs, replaces same-index items cleanly, and preserves opt-in boundary", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	app:seed_run({
		id = "run-two",
		title = "Run Two",
		project = "personal",
		inbox_status = "waiting",
		prompt = "Prompt unique to run two",
	})
	app:seed_run({
		id = "run-one",
		title = "Run One",
		project = "personal",
		inbox_status = "waiting",
		prompt = "Prompt unique to run one",
	})

	-- Open run-one and verify its transcript item.
	click_button(app, "Run One", 244)
	click_button(app, "Open the run", 244)
	app:assert_route('Run(RunId("run-one"))')
	t.equal(has_text(app, "Prompt unique to run one", 244), true)
	t.equal(has_text(app, "Prompt unique to run two", 244), false)

	-- Switch to run-two via sidebar and confirm no stale text from run-one leaks.
	click_button(app, "Run Two")
	app:assert_route('Run(RunId("run-two"))')
	t.equal(has_text(app, "Prompt unique to run two", 244), true, "new run item renders")
	t.equal(has_text(app, "Prompt unique to run one", 244), false, "no stale text from previous run")

	-- Replace the item at the same numeric index (index 0) on run-two.
	app:seed_run({
		id = "run-two",
		title = "Run Two",
		project = "personal",
		inbox_status = "waiting",
		prompt = "Replaced prompt at index zero",
	})
	t.equal(has_text(app, "Replaced prompt at index zero", 244), true, "replacement item renders")
	t.equal(has_text(app, "Prompt unique to run two", 244), false, "old item at same index is gone")
	app:assert_layout_clean()
end)

t.screen("client_transcript_page opens directly on bundled client root", function(app)
	app:desktop()
	app:open("new")
	require("ui").assert_default_root(app)
	app:assert_layout_clean()
end)
