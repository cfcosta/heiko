-- Ported Compare forks decisions with exact (main_id, fork_id) binding and trusted drop confirm (#355).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, require_client_root =
	ui.find_button, ui.click_button, ui.assert_default_root

local function open_client_compare(app, mode)
	app[mode](app)
	app:open("client-inbox")
	app:open("run")
	app:open("compare")
	app:take_events()
	require_client_root(app, 'Compare { main: RunId("retry-after"), fork: RunId("backoff") }')
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_compare " .. mode .. " keeps exact main/fork IDs, confirms DropChild via trusted slot, and preserves Back history",
		function(app)
			open_client_compare(app, mode)
			local min_x = mode == "desktop" and 244 or nil
			app:assert_text("Main")
			app:assert_text("Fork")
			app:assert_layout_clean()
			ui.quiet(app)

			-- 1. Keep main targets exact main_id ("retry-after").
			click_button(app, "Keep main", min_x)
			local main_events = ui.events(app, "KeepBranch")
			t.equal(#main_events, 1, mode .. ": Keep main emits one KeepBranch")
			t.equal(main_events[1].run, "retry-after", mode .. ": Keep main targets exact main_id")

			-- 2. Keep fork targets exact fork_id ("backoff"), distinct from main_id.
			click_button(app, "Keep fork", min_x)
			local fork_events = ui.events(app, "KeepBranch")
			t.equal(#fork_events, 1, mode .. ": Keep fork emits one KeepBranch")
			t.equal(fork_events[1].run, "backoff", mode .. ": Keep fork targets exact fork_id")
			t.equal(fork_events[1].run ~= "retry-after", true, mode .. ": fork_id is never swapped with main_id")

			-- 3. Drop fork opens confirm prompt with zero events; Cancel dismisses it cleanly.
			click_button(app, "Drop fork", min_x)
			ui.quiet(app)
			assert(find_button(app, "Confirm drop fork", min_x) ~= nil, mode .. ": Confirm drop fork visible")

			click_button(app, "Cancel drop", min_x)
			ui.quiet(app)
			t.equal(
				find_button(app, "Confirm drop fork", min_x),
				nil,
				mode .. ": Cancel drop removes confirm button"
			)

			-- 4. Reopen Drop fork and confirm -> emits DropChild for fork_id only.
			click_button(app, "Drop fork", min_x)
			ui.quiet(app)
			assert(find_button(app, "Confirm drop fork", min_x) ~= nil, mode .. ": Confirm drop fork visible on reopen")
			click_button(app, "Confirm drop fork", min_x)
			local drop_events = ui.events(app, "DropChild")
			t.equal(#drop_events, 1, mode .. ": confirm emits exactly one DropChild")
			t.equal(drop_events[1].run, "backoff", mode .. ": DropChild targets exact fork_id")
			t.equal(
				find_button(app, "Confirm drop fork", min_x),
				nil,
				mode .. ": confirm button clears after dispatch"
			)
			app:assert_layout_clean()

			-- 5. Back returns to previous run route with zero decision events.
			click_button(app, "Back", min_x)
			ui.quiet(app)
			t.equal(app:route(), 'Run(RunId("retry-after"))', mode .. ": Back preserves route history")
			app:assert_layout_clean()
		end
	)
end

t.screen("client_compare invalidates open drop confirmation when fork is dropped before confirming", function(app)
	open_client_compare(app, "desktop")
	local min_x = 244

	click_button(app, "Drop fork", min_x)
	ui.quiet(app)
	assert(find_button(app, "Confirm drop fork", min_x) ~= nil, "Confirm drop fork visible")

	app:host_update({
		Dropped = {
			run = "backoff",
			result = { Ok = json.decode("null") },
		},
	})
	t.equal(#ui.events(app, "DropChild"), 0, "dropped fork emits no stale DropChild")
	t.equal(
		find_button(app, "Confirm drop fork", min_x),
		nil,
		"dropped fork clears open confirmation without emitting stale DropChild"
	)
	assert(find_button(app, "Back", min_x) ~= nil, "Back stays available after fork drops")
	app:assert_layout_clean()
end)

t.screen("client_compare opens directly on bundled client root", function(app)
	app:desktop()
	app:open("compare")
	require_client_root(app)
	app:assert_layout_clean()
end)
