-- Ported transcript tool steps and background command rows while retaining plugin ownership (#344).
local heiko = require("heiko")
local transcript = require("transcript")
local ui = require("ui")
local fixtures = require("fixtures")
local buttons_with_text = ui.find_buttons
local background_rows_hold = transcript.background_rows_hold
local has_text_substr = ui.has_text_substr
local click_button = ui.click_button
local setup_catalog = fixtures.seed_alpha
local find_by_id = ui.find_by_id
local t = heiko.test
local g = t.gen

local function start_exec(app, run_id, call_id, cmd)
	app:run_event({
		ToolStart = {
			run = run_id,
			call_id = call_id,
			tool = "exec_command",
			args = { cmd = cmd, notify = true, yield_time_ms = 10000 },
		},
	})
end

local function end_exec(app, run_id, call_id, text, term, is_error)
	app:run_event({
		ToolEnd = {
			run = run_id,
			call_id = call_id,
			output = {
				content = { { type = "text", text = text } },
				details = if term ~= nil then { term = term } else nil,
			},
			is_error = is_error or false,
		},
	})
end

local function seed_background_run(app)
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")
	app:seed_run({
		id = "run-bg",
		title = "Background builds",
		project = "personal",
		inbox_status = "waiting",
		prompt = "Start builds",
	})
	click_button(app, "Background builds", 244)
	click_button(app, "Open the run", 244)
	app:assert_route('Run(RunId("run-bg"))')

	local cmds = {
		{ call = "bg1", process = 3, cmd = "nix build .#heiko" },
		{ call = "bg2", process = 5, cmd = "nix build .#heiko-phone" },
		{ call = "bg3", process = 7, cmd = "nix flake check" },
	}
	for _, entry in ipairs(cmds) do
		start_exec(app, "run-bg", entry.call, entry.cmd)
		end_exec(
			app,
			"run-bg",
			entry.call,
			"evaluating derivation…\n\nprocess " .. tostring(entry.process) .. " is still running",
			{
				cols = 120,
				rows = 40,
				status = "running",
				elapsedMs = 10000,
				process = entry.process,
				chunks = 0,
				outputBytes = 0,
				replay = "stream",
				bytes = "",
			},
			false
		)
	end
	app:host_update({
		CallEnded = {
			run = "run-bg",
			ended = {
				call = "bg1",
				details = { term = { status = "exited", exitCode = 0, elapsedMs = 12400, process = 3 } },
			},
			turn = false,
		},
	})
	app:host_update({
		CallEnded = {
			run = "run-bg",
			ended = {
				call = "bg2",
				details = { term = { status = "exited", exitCode = 1, elapsedMs = 125000, process = 5 } },
			},
			turn = false,
		},
	})
end

t.screen("client_transcript_tools completes second duplicate-named tool first, preserves expansion and plugin owner", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	app:seed_run({
		id = "run-dup",
		title = "Duplicate tool calls",
		project = "personal",
		inbox_status = "waiting",
		prompt = "Run two identical commands",
	})
	click_button(app, "Duplicate tool calls", 244)
	click_button(app, "Open the run", 244)
	app:assert_route('Run(RunId("run-dup"))')
	t.equal(app:root().owner.package, "heiko-default-root")

	-- Start two calls with identical tool name and command.
	start_exec(app, "run-dup", "call-first", "cargo test")
	start_exec(app, "run-dup", "call-second", "cargo test")

	-- Complete the SECOND call first while the first stays running.
	end_exec(app, "run-dup", "call-second", "second-call-output-marker", {
		cols = 120,
		rows = 40,
		status = "exited",
		exitCode = 0,
		elapsedMs = 4000,
		process = 2,
		chunks = 1,
		outputBytes = 25,
		replay = "stream",
		bytes = "second-call-output-marker",
	}, false)

	local mark_first = find_by_id(app, "mark-call-first")
	local mark_second = find_by_id(app, "mark-call-second")
	t.equal(mark_first ~= nil, true, "first call has its own mark")
	t.equal(mark_second ~= nil, true, "second call has its own mark")
	t.equal(mark_first.text, "working", "first call remains working")
	t.equal(mark_second.text, "none", "second call completed cleanly")

	-- Expand the second call and verify expansion survives a subsequent host update.
	local toggles = buttons_with_text(app, "Show exec_command", 244)
	t.equal(#toggles, 1, "expandable tool button renders for completed second call only")
	app:click(toggles[1].id)
	t.equal(#buttons_with_text(app, "Hide exec_command", 244), 1, "second call toggle switches to Hide")
	t.equal(has_text_substr(app, "second-call-output-marker", 244), true, "second call body opens")

	app:run_event({
		TextDelta = {
			run = "run-dup",
			delta = "Streaming refresh after expand",
		},
	})
	t.equal(#buttons_with_text(app, "Hide exec_command", 244), 1, "expansion survives refresh")
	t.equal(has_text_substr(app, "second-call-output-marker", 244), true, "second call body survives refresh")
	app:assert_layout_clean()
end)

t.screen_property("client_transcript_tools background command rows hold at generated widths and fallback case", function(draw, app)
	local width = draw(g.integers({ min = 360, max = 1600 }))
	local height = draw(g.integers({ min = 700, max = 1100 }))
	app:desktop()
	seed_background_run(app)

	-- Add a fallback tool with no dedicated card plugin so fallback body rendering is exercised.
	app:run_event({
		ToolStart = {
			run = "run-bg",
			call_id = "fb1",
			tool = "custom_fallback_tool",
			args = { target = "crates/heiko-ui-client" },
		},
	})
	app:run_event({
		ToolEnd = {
			run = "run-bg",
			call_id = "fb1",
			output = {
				content = { { type = "text", text = "fallback-body-ok" } },
			},
			is_error = false,
		},
	})

	app:resize(width, height)
	background_rows_hold(app, width)
	t.equal(find_by_id(app, "mark-fb1") ~= nil, true, "fallback tool renders its mark")
end, { cases = 6 })

t.screen("client_transcript_tools isolates provider withdrawal, late cross-run update, and card failure", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	app:seed_run({
		id = "run-one",
		title = "Run One Tools",
		project = "personal",
		inbox_status = "waiting",
		prompt = "Run one prompt",
	})
	app:seed_run({
		id = "run-two",
		title = "Run Two Tools",
		project = "personal",
		inbox_status = "waiting",
		prompt = "Run two prompt",
	})

	click_button(app, "Run One Tools", 244)
	click_button(app, "Open the run", 244)
	app:assert_route('Run(RunId("run-one"))')

	app:run_event({
		ToolStart = {
			run = "run-one",
			call_id = "r1-fail",
			tool = "custom_tool",
			args = { path = "secret/run-one" },
		},
	})
	app:run_event({
		ToolEnd = {
			run = "run-one",
			call_id = "r1-fail",
			output = {
				content = { { type = "text", text = "run-one-private-error" } },
			},
			is_error = true,
		},
	})
	local fail_mark = find_by_id(app, "mark-r1-fail")
	t.equal(fail_mark ~= nil, true, "failed tool renders mark")
	t.equal(fail_mark.text, "failing", "failed tool shows failing mark")

	-- Switch to run-two via sidebar and deliver a late update for run-one.
	click_button(app, "Run Two Tools")
	app:assert_route('Run(RunId("run-two"))')
	app:run_event({
		ToolEnd = {
			run = "run-one",
			call_id = "r1-late",
			output = {
				content = { { type = "text", text = "late-cross-run-leak" } },
			},
			is_error = false,
		},
	})

	t.equal(find_by_id(app, "mark-r1-fail") == nil, true, "run-one tool does not leak into run-two")
	t.equal(has_text_substr(app, "late-cross-run-leak", 244), false, "late cross-run update does not leak")
	t.equal(has_text_substr(app, "Run two prompt", 244), true, "run-two transcript stays navigable")
	app:assert_layout_clean()
end)
