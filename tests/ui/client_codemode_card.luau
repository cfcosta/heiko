-- Stream nested calls, reopen their stored results, and isolate malformed details.
local fixtures = require("fixtures")
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local has_text_substr = ui.has_text_substr
local click_button, find_button, require_client_root =
	ui.click_button, ui.find_button, ui.assert_default_root

local INERT_SCRIPT = '-- INERT_MARKER_DO_NOT_EVAL\nerror("must never execute")\n'

local function setup_run(app, run_id, title)
	app:seed_catalog({
		owners = fixtures.owners({
			{ id = "agent-0199b283-f06a-722b-8c75-476700ee1000", name = "Alpha" },
		}),
	})
	app:host_update({ History = json.decode("[]") })
	app:open("client-conversations")
	require_client_root(app)
	app:seed_run({
		id = run_id,
		title = title,
		owner = "agent-0199b283-f06a-722b-8c75-476700ee1000",
		status = "waiting",
		prompt = "Run codemode script",
	})
	click_button(app, title, 244)
	app:assert_route('Run(RunId("' .. run_id .. '"))')
	require_client_root(app)
end

t.screen(
	"client_codemode_card_streams_out_of_order_matches_stored_and_reopens_from_active_work",
	function(app)
		app:desktop()
		setup_run(app, "run-cm-live", "Codemode Live")
		app:take_events()

		-- Start codemode script and stream two nested calls, completing 2 before 1.
		app:run_event({
			ToolStart = {
				run = "run-cm-live",
				call_id = "cm-1",
				tool = "codemode",
				args = { code = INERT_SCRIPT },
			},
		})
		app:run_event({
			ToolStart = {
				run = "run-cm-live",
				call_id = "cm-1/1",
				parent = "cm-1",
				tool = "read",
				args = { path = "README.md" },
			},
		})
		app:run_event({
			ToolStart = {
				run = "run-cm-live",
				call_id = "cm-1/2",
				parent = "cm-1",
				tool = "grep",
				args = { query = "codemode" },
			},
		})
		app:run_event({
			ToolEnd = {
				run = "run-cm-live",
				call_id = "cm-1/2",
				parent = "cm-1",
				output = {
					content = { { type = "text", text = "pattern not found" } },
				},
				is_error = true,
			},
		})
		app:run_event({
			ToolEnd = {
				run = "run-cm-live",
				call_id = "cm-1/1",
				parent = "cm-1",
				output = {
					content = { { type = "text", text = "readme ok" } },
				},
				is_error = false,
			},
		})

		-- Open calls while live and expand nested call 2.
		click_button(app, "Show codemode read, grep (2 calls)", 244)
		t.equal(has_text_substr(app, "1 of 2 failed", 244), true, "live error summary shown")
		app:assert_layout_clean()

		-- Replace live data with stored ToolEnd details.
		app:run_event({
			ToolEnd = {
				run = "run-cm-live",
				call_id = "cm-1",
				output = {
					content = { { type = "text", text = "ok" } },
					details = {
						calls = {
							{
								id = "cm-1/1",
								name = "read",
								args = '{"path":"README.md"}',
								status = "ok",
								ms = 14,
							},
							{
								id = "cm-1/2",
								name = "grep",
								args = '{"query":"codemode"}',
								status = "error",
								ms = 22,
								error = "pattern not found",
							},
						},
						complete = true,
						wall_ms = 1200,
						output = {
							{ kind = "text", text = "printed-output-marker" },
						},
						store = { saved = 2, deleted = 1 },
					},
				},
				is_error = false,
			},
		})

		t.equal(has_text_substr(app, "1.2 s", 244), true, "stored elapsed label shown")
		t.equal(has_text_substr(app, "1 of 2 failed", 244), true, "stored error summary matches live")
		t.equal(has_text_substr(app, "2 saved · 1 deleted", 244), true, "committed write counts shown")

		-- Toggle script and printed output; script displays inert marker without execution.
		click_button(app, "Show the script", 244)
		t.equal(has_text_substr(app, "INERT_MARKER_DO_NOT_EVAL", 244), true, "inert script rendered")
		click_button(app, "Show what it printed", 244)
		t.equal(has_text_substr(app, "printed-output-marker", 244), true, "printed output rendered")

		-- Navigate away and reopen the run to verify stored state stays consistent.
		click_button(app, "Active work")
		app:assert_route("Active")
		click_button(app, "Codemode Live", 244)
		app:assert_route('Run(RunId("run-cm-live"))')
		t.equal(has_text_substr(app, "1.2 s", 244), true, "elapsed preserved after reopen")
		t.equal(has_text_substr(app, "1 of 2 failed", 244), true, "error summary preserved after reopen")
		app:assert_layout_clean()

		-- Verify bounded phone layout.
		for _, width in { 390, 360 } do
			app:resize(width, 844)
			app:assert_layout_clean()
		end
	end
)

t.screen(
	"client_codemode_card_isolates_malformed_details_and_cross_call_expansion",
	function(app)
		app:desktop()
		setup_run(app, "run-cm-edge", "Codemode Edge")
		app:take_events()

		-- Two distinct codemode cards + one malformed stored card.
		app:run_event({
			ToolStart = {
				run = "run-cm-edge",
				call_id = "cm-a",
				tool = "codemode",
				args = { code = INERT_SCRIPT },
			},
		})
		app:run_event({
			ToolEnd = {
				run = "run-cm-edge",
				call_id = "cm-a",
				output = {
					content = { { type = "text", text = "ok" } },
					details = {
						calls = {
							{
								id = "cm-a/1",
								name = "read",
								args = '{"path":"a.rs"}',
								status = "ok",
								ms = 10,
							},
						},
						complete = true,
						wall_ms = 250,
					},
				},
				is_error = false,
			},
		})

		app:run_event({
			ToolStart = {
				run = "run-cm-edge",
				call_id = "cm-b",
				tool = "codemode",
				args = { code = "return 2" },
			},
		})
		app:run_event({
			ToolEnd = {
				run = "run-cm-edge",
				call_id = "cm-b",
				output = {
					content = { { type = "text", text = "ok" } },
					details = {
						calls = {
							{
								id = "cm-b/1",
								name = "ls",
								args = '{"path":"."}',
								status = "ok",
								ms = 12,
							},
						},
						complete = true,
						wall_ms = 300,
					},
				},
				is_error = false,
			},
		})

		app:run_event({
			ToolStart = {
				run = "run-cm-edge",
				call_id = "cm-bad",
				tool = "codemode",
				args = { code = "return 3" },
			},
		})
		app:run_event({
			ToolEnd = {
				run = "run-cm-edge",
				call_id = "cm-bad",
				output = {
					content = { { type = "text", text = "ok" } },
					details = { calls = "corrupt" },
				},
				is_error = false,
			},
		})

		-- Expanding cm-a must not expand cm-b.
		click_button(app, "Show codemode read (1 call)", 244)
		t.equal(#ui.find_buttons(app, "Show the script", 244), 1, "only one script is available")
		t.equal(find_button(app, "Hide codemode read (1 call)", 244) ~= nil, true, "cm-a opened")
		t.equal(find_button(app, "Show codemode ls (1 call)", 244) ~= nil, true, "cm-b stayed closed")
		t.equal(has_text_substr(app, "malformed", 244), true, "malformed card surfaces fallback")
		t.equal(has_text_substr(app, "Malformed codemode call details", 244), true, "malformed never infers ok")
		app:assert_layout_clean()
		app:resize(360, 844)
		app:assert_layout_clean()
		t.equal(has_text_substr(app, "Malformed codemode call details"), true, "the phone shows the same error")
	end
)
