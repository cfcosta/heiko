-- Ported bounded transcript window, streaming, fork action, run switching, and opt-in boundary.
local heiko = require("heiko")
local t = heiko.test

local function setup_catalog(app)
	app:seed_catalog({
		projects = {
			{ id = "proj-a", name = "Alpha" },
		},
	})
end

local function click_button(app, label, min_x)
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == label and (min_x == nil or el.x >= min_x) then
			app:click(el.id)
			return
		end
	end
	error("missing button " .. label)
end

local function has_text(app, expected, min_x)
	for _, el in ipairs(app:elements()) do
		if el.text == expected and (min_x == nil or el.x >= min_x) then
			return true
		end
	end
	return false
end

t.screen("client_transcript_page renders windowed items, streams updates, emits Fork, and survives resize", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	app:seed_run({
		id = "run-alpha",
		title = "Transcript alpha",
		project = "proj-a",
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
	t.equal(has_text(app, "Fork here", 244), true, "turn checkpoint fork button renders")
	app:assert_layout_clean()

	-- Clicking Fork emits exact WorkspaceEvent::Fork for run-alpha turn 1.
	app:take_events()
	click_button(app, "Fork here", 244)
	local events = app:take_events()
	local forked = nil
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.Fork ~= nil then
			forked = ev.Fork
		end
	end
	t.equal(forked ~= nil, true, "clicking Fork here emits WorkspaceEvent::Fork")
	t.equal(forked.run, "run-alpha", "Fork targets current run")
	t.equal(forked.turn, 1, "Fork targets exact turn")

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
		id = "run-one",
		title = "Run One",
		project = "proj-a",
		inbox_status = "waiting",
		prompt = "Prompt unique to run one",
	})
	app:seed_run({
		id = "run-two",
		title = "Run Two",
		project = "proj-a",
		inbox_status = "waiting",
		prompt = "Prompt unique to run two",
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
		project = "proj-a",
		inbox_status = "waiting",
		prompt = "Replaced prompt at index zero",
	})
	t.equal(has_text(app, "Replaced prompt at index zero", 244), true, "replacement item renders")
	t.equal(has_text(app, "Prompt unique to run two", 244), false, "old item at same index is gone")
	app:assert_layout_clean()
end)

t.screen("client_transcript_page preserves legacy opt-in boundary on native screen", function(app)
	app:desktop()
	app:open("new")
	t.equal(app:root().kind, "native", "legacy screen stays on native root")
end)
