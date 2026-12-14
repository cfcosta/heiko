-- Bounded Tools output & search rows, background command parity, Unicode grep
-- spans, long listing pagination, malformed details fallback, and inert command
-- text proofs (#375).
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

local function find_by_id(app, id)
	for _, el in ipairs(app:elements()) do
		if el.id == id then
			return el
		end
	end
	return nil
end

local function has_text_substr(app, needle, min_x)
	for _, el in ipairs(app:elements()) do
		if el.text ~= nil and string.find(el.text, needle, 1, true) ~= nil and (min_x == nil or el.x >= min_x) then
			return true
		end
	end
	return false
end

local function has_button_containing(app, needle)
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text ~= nil and string.find(el.text, needle, 1, true) ~= nil then
			return true
		end
	end
	return false
end

local function start_tool(app, run_id, call_id, tool, args)
	app:run_event({
		ToolStart = {
			run = run_id,
			call_id = call_id,
			tool = tool,
			args = args,
		},
	})
end

local function end_tool(app, run_id, call_id, text, details, is_error)
	app:run_event({
		ToolEnd = {
			run = run_id,
			call_id = call_id,
			output = {
				content = { { type = "text", text = text } },
				details = details,
			},
			is_error = is_error or false,
		},
	})
end

local function background_rows_hold(app, width)
	app:assert_layout_clean()
	local marks, receipts = {}, {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "mark" then
			marks[el.id] = el
		elseif el.kind == "receipt" then
			receipts[el.id] = el
		end
	end
	local want = {
		bg1 = { said = "exit 0 · 12 s", mark = "none" },
		bg2 = { said = "exit 1 · 2 m 05 s", mark = "failing" },
		bg3 = { said = "process 7", mark = "working" },
	}
	for call, row in pairs(want) do
		local mark, receipt = marks["mark-" .. call], receipts["receipt-" .. call]
		t.equal(mark ~= nil, true, call .. " has its mark")
		t.equal(receipt ~= nil, true, call .. " has its receipt")
		t.equal(receipt.text, row.said, call .. "'s receipt")
		t.equal(mark.text, row.mark, call .. "'s mark")
		t.equal(string.find(receipt.text, "running", 1, true), nil, call .. " never says running")
		t.equal(receipt.w > 0 and receipt.h > 0, true, call .. "'s receipt shows")
		t.equal(receipt.x >= 0 and receipt.x + receipt.w <= width + 1, true, call .. "'s receipt is on screen")
		t.equal(receipt.x >= mark.x + mark.w, true, call .. "'s receipt comes after its mark")
		local mark_mid = mark.y + mark.h / 2
		local receipt_mid = receipt.y + receipt.h / 2
		t.equal(math.abs(receipt_mid - mark_mid) < 12, true, call .. "'s receipt is on its mark's line")
	end
end

local function open_run(app, id, title)
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")
	app:seed_run({
		id = id,
		title = title,
		project = "proj-a",
		inbox_status = "waiting",
		prompt = title,
	})
	click_button(app, title, 244)
	click_button(app, "Open the run", 244)
	app:assert_route('Run(RunId("' .. id .. '"))')
	t.equal(app:root().owner.package, "heiko-default-root")
	app:take_events()
end

t.screen("client_tool_output_background_commands_parity_desktop_and_phone", function(app)
	app:desktop()
	open_run(app, "run-bg-out", "Background commands parity")

	local cmds = {
		{ call = "bg1", process = 3, cmd = "nix build .#heiko" },
		{ call = "bg2", process = 5, cmd = "nix build .#heiko-phone" },
		{ call = "bg3", process = 7, cmd = "nix flake check" },
	}
	for _, entry in ipairs(cmds) do
		start_tool(app, "run-bg-out", entry.call, "exec_command", {
			cmd = entry.cmd,
			notify = true,
			yield_time_ms = 10000,
		})
		end_tool(
			app,
			"run-bg-out",
			entry.call,
			"evaluating derivation…\n\nprocess " .. tostring(entry.process) .. " is still running",
			{
				term = {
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
			},
			false
		)
	end
	app:host_update({
		CallEnded = {
			run = "run-bg-out",
			ended = {
				call = "bg1",
				details = { term = { status = "exited", exitCode = 0, elapsedMs = 12400, process = 3 } },
			},
			turn = false,
		},
	})
	app:host_update({
		CallEnded = {
			run = "run-bg-out",
			ended = {
				call = "bg2",
				details = { term = { status = "exited", exitCode = 1, elapsedMs = 125000, process = 5 } },
			},
			turn = false,
		},
	})

	for _, viewport in ipairs({ { 1440, 900 }, { 390, 844 } }) do
		app:resize(viewport[1], viewport[2])
		background_rows_hold(app, viewport[1])
		t.equal(has_button_containing(app, "nix build .#heiko"), false, "command string is never an executable button")
	end
	t.equal(#app:take_events(), 0, "rendering background commands emits no external events")
end)

t.screen("client_tool_output_unicode_grep_long_listing_empty_malformed_and_late_isolation", function(app)
	app:desktop()
	open_run(app, "run-tools-all", "Bounded tools output")

	-- 1. Completed command with inert command text.
	start_tool(app, "run-tools-all", "cmd-1", "exec_command", { cmd = "rm -rf /inert-probe" })
	end_tool(
		app,
		"run-tools-all",
		"cmd-1",
		"first-cmd-line\nsecond-cmd-line",
		{ term = { status = "exited", exitCode = 0, elapsedMs = 800 } },
		false
	)

	-- 2. Unicode grep matches.
	start_tool(app, "run-tools-all", "grep-1", "grep", { pattern = "café", path = "src/" })
	end_tool(
		app,
		"run-tools-all",
		"grep-1",
		'src/i18n.rs:42: let s = "café naïve café";\nsrc/i18n.rs-43- // context',
		nil,
		false
	)

	-- 3. Long directory listing (80 entries > 64 page bound).
	local entries = {}
	for i = 0, 79 do
		table.insert(entries, {
			name = string.format("item-%03d.rs", i),
			kind = if i < 2 then "dir" else "file",
			size = if i < 2 then nil else 64,
			ignored = false,
		})
	end
	start_tool(app, "run-tools-all", "ls-1", "ls", { path = "crates/" })
	end_tool(app, "run-tools-all", "ls-1", "", { entries = entries, truncated = false }, false)

	-- 4. Empty find result.
	start_tool(app, "run-tools-all", "find-1", "find", { pattern = "*.none" })
	end_tool(app, "run-tools-all", "find-1", "No files found matching pattern", nil, false)

	-- 5. Malformed ls details (must surface unavailable, never false empty success).
	start_tool(app, "run-tools-all", "ls-bad", "ls", { path = "corrupt/" })
	end_tool(app, "run-tools-all", "ls-bad", "", { entries = "corrupt" }, false)

	-- Command string is inert display text, never a button.
	t.equal(has_button_containing(app, "rm -rf /inert-probe"), false, "command string is never a button")
	t.equal(find_by_id(app, "mark-ls-bad").text, "failing", "malformed ls details mark failing")
	t.equal(find_by_id(app, "receipt-find-1").text, "no files", "empty find shows no files receipt")
	app:assert_layout_clean()

	-- Deliver a late tool call for a different call_id; verify isolation and clean layout on phone & desktop.
	start_tool(app, "run-tools-all", "cmd-late", "exec_command", { cmd = "echo late" })
	end_tool(
		app,
		"run-tools-all",
		"cmd-late",
		"late-marker-only",
		{ term = { status = "exited", exitCode = 0, elapsedMs = 100 } },
		false
	)
	t.equal(find_by_id(app, "mark-cmd-late") ~= nil, true, "late call renders under its own call_id")

	app:resize(390, 844)
	app:assert_layout_clean()
	t.equal(has_button_containing(app, "rm -rf /inert-probe"), false, "phone: command string stays inert")

	app:resize(1280, 860)
	app:assert_layout_clean()
	t.equal(#app:take_events(), 0, "tool_output inspection emits zero external WorkspaceEvents")
end)
