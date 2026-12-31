-- Ported VCS status, diff, and log cards with keyed file selection and
-- full-ID change picking on desktop and phone (#377).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local click_button, has_text, require_client_root =
	ui.click_button, ui.has_text, ui.assert_default_root

local ID_A = "kmpqrstu00000000000000000000000a"
local ID_B = "kmpqrstu00000000000000000000000b"

local function change_info(id, description, working_copy)
	return {
		change_id = id,
		commit_id = id .. "-commit",
		description = description,
		empty = false,
		conflict = false,
		immutable = false,
		working_copy = working_copy or false,
		divergent = false,
		bookmarks = json.decode("[]"),
	}
end

local function seed_vcs_run(app, mode, run_id)
	fixtures.seed_alpha(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-conversations")
	require_client_root(app)
	app:seed_run({
		id = run_id,
		title = "VCS cards run",
		owner = "agent-0199b283-f06a-722b-8c75-476700ee1000",
		status = "waiting",
		prompt = "Inspect repo diff and log",
	})
	if mode == "phone" then
		click_button(app, "Chats")
		click_button(app, "VCS cards run")
	else
		click_button(app, "VCS cards run", 244)
	end
	app:assert_route('Run(RunId("' .. run_id .. '"))')
	app:take_events()

	local diff_one = "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,1 +1,2 @@\n keep\n+call-one-marker\n"
	local diff_two = "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,1 +1,2 @@\n keep\n+call-two-marker\n"

	app:run_event({
		ToolStart = { run = run_id, call_id = "call-diff-1", tool = "vcs_diff", args = {} },
	})
	app:run_event({
		ToolEnd = {
			run = run_id,
			call_id = "call-diff-1",
			output = {
				content = { { type = "text", text = diff_one } },
				details = {
					change = change_info(ID_A, "feat(vcs): first diff", false),
					files = { { path = "src/lib.rs", kind = "modified" } },
					diff = diff_one,
					truncated = false,
				},
			},
			is_error = false,
		},
	})

	app:run_event({
		ToolStart = { run = run_id, call_id = "call-diff-2", tool = "vcs_diff", args = {} },
	})
	app:run_event({
		ToolEnd = {
			run = run_id,
			call_id = "call-diff-2",
			output = {
				content = { { type = "text", text = diff_two } },
				details = {
					change = change_info(ID_B, "feat(vcs): second diff", false),
					files = { { path = "src/lib.rs", kind = "modified" } },
					diff = diff_two,
					truncated = false,
				},
			},
			is_error = false,
		},
	})

	app:run_event({
		ToolStart = { run = run_id, call_id = "call-log-1", tool = "vcs_log", args = {} },
	})
	app:run_event({
		ToolEnd = {
			run = run_id,
			call_id = "call-log-1",
			output = {
				content = { { type = "text", text = "log" } },
				details = {
					changes = {
						change_info(ID_A, "feat(vcs): first shared prefix", true),
						change_info(ID_B, "feat(vcs): second shared prefix", false),
					},
					more = false,
				},
			},
			is_error = false,
		},
	})

	app:run_event({
		ToolStart = { run = run_id, call_id = "call-bad", tool = "vcs_diff", args = {} },
	})
	app:run_event({
		ToolEnd = {
			run = run_id,
			call_id = "call-bad",
			output = {
				content = { { type = "text", text = "corrupt" } },
				details = { bad = true },
			},
			is_error = false,
		},
	})
	app:take_events()
end

local function find_button_substr(app, needle, min_x)
	for _, el in ipairs(app:elements()) do
		if
			el.kind == "button"
			and (min_x == nil or el.x >= min_x)
			and (
				(el.text ~= nil and string.find(el.text, needle, 1, true) ~= nil)
				or (el.label ~= nil and string.find(el.label, needle, 1, true) ~= nil)
			)
		then
			return el
		end
	end
	return nil
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_vcs_cards " .. mode .. " isolates identical paths across calls, picks full change IDs, and renders fallback",
		function(app)
			app[mode](app)
			local run_id = "run-vcs-" .. mode
			local min_x = if mode == "desktop" then 244 else nil
			seed_vcs_run(app, mode, run_id)
			app:assert_layout_clean()

			-- Malformed tool details render bounded fallback copy.
			t.equal(has_text(app, "Malformed vcs_diff details."), true)

			-- Expand src/lib.rs in call-diff-1 only.
			local fid1 = "file:" .. run_id .. ":call-diff-1:src/lib.rs"
			local btn1 = assert(find_button_substr(app, "src/lib.rs", min_x), "missing call-diff-1 file button")
			app:click(btn1.id)
			local toggle_events = app:take_events()
			t.equal(#toggle_events, 1, "toggling file emits one Ui event")
			assert(toggle_events[1].Ui ~= nil, "expected Ui event only (no repo mutation)")
			t.equal(toggle_events[1].Ui.event.plugin, "heiko-vcs")
			t.equal(toggle_events[1].Ui.event.key, fid1 .. ".open")
			t.equal(toggle_events[1].Ui.event.value, true)

			app:assert_text("call-one-marker")
			ui.assert_not_text(app, "call-two-marker", "second call diff must stay collapsed")

			-- Collapse the file again: on the phone the open diff pushes the
			-- log rows below the composer, and the harness cannot scroll.
			app:click(btn1.id)
			local collapse_events = app:take_events()
			t.equal(#collapse_events, 1, "collapsing file emits one Ui event")
			t.equal(collapse_events[1].Ui.event.key, fid1 .. ".open")
			t.equal(collapse_events[1].Ui.event.value, json.null, "collapsing clears the open key")
			ui.assert_not_text(app, "call-one-marker", "collapsed diff is removed")

			-- Pick the second shared-prefix revision by full change_id.
			local pick_btn = assert(
				find_button_substr(app, ID_B, min_x),
				"missing full-ID log change button"
			)
			app:assert_hittable(pick_btn.id)
			app:click(pick_btn.id)
			local pick_events = app:take_events()
			t.equal(#pick_events, 1, "picking change emits one Ui event")
			assert(pick_events[1].Ui ~= nil, "expected Ui event only (no repo mutation)")
			t.equal(pick_events[1].Ui.event.plugin, "heiko-vcs")
			t.equal(pick_events[1].Ui.event.key, "pick:" .. run_id .. ":call-log-1")
			t.equal(pick_events[1].Ui.event.value, ID_B)

			-- The picked change's detail card shows the label and the full ID
			-- as two cells of one row.
			app:assert_text("change")
			t.equal(
				ui.find_kind(app, "text", ID_B) ~= nil,
				true,
				"detail card shows the full change ID " .. ID_B
			)
			app:assert_layout_clean()
		end
	)
end

t.screen("client_vcs_cards keeps change totals visible beside a long subject at the desktop breakpoint", function(app)
	app:resize(720, 600)
	app:open("show")
	require_client_root(app)
	app:assert_layout_clean()
	app:assert_text("vcs_show")
	app:assert_text("+20 −12")
	t.equal(ui.has_text_substr(app, "honor retry-after"), true)
end)
