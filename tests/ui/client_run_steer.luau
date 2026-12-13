-- Ported active-run steering, cancel, pending-message recovery, and ended-run bar.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local click_button, find_button, has_text = ui.click_button, ui.find_button, ui.has_text

local function setup_catalog(app)
	app:seed_catalog({
		projects = {
			{ id = "proj-a", name = "Alpha" },
			{ id = "proj-b", name = "Beta" },
		},
	})
end

local function send_steer(app, expected_run, text)
	app:take_events()
	app:click("composer-input")
	app:type(text)
	app:click("composer-submit")
	local sent = {}
	for _, ev in ipairs(app:take_events()) do
		if ev.Say then
			table.insert(sent, ev.Say)
		end
	end
	t.equal(#sent, 1, "submitting steer emits one Say event")
	t.equal(sent[1].run, expected_run)
	t.equal(sent[1].text, text)
	t.equal(type(sent[1].request), "string")
	return sent[1]
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_run_steer " .. mode .. " recovers failed steer without clobbering newer draft, dismisses, and cancels active turn",
		function(app)
			app[mode](app)
			setup_catalog(app)
			app:host_update({ History = json.decode("[]") })
			app:open("client-inbox")
			t.equal(app:root().owner.package, "heiko-default-root")

			local min_x = mode == "desktop" and 244 or nil
			app:seed_run({
				id = "run-live",
				title = "Live steering run",
				project = "proj-a",
				status = "running",
				inbox_status = "running",
				prompt = "Work in progress",
			})
			if mode == "phone" then
				click_button(app, "Runs")
				click_button(app, "Live steering run")
			else
				click_button(app, "Live steering run")
			end
			app:assert_route('Run(RunId("run-live"))')
			t.equal(app:root().owner.package, "heiko-default-root")
			app:assert_layout_clean()

			-- Send steer -> fail -> type newer draft -> Restore appends without clobbering.
			local first = send_steer(app, "run-live", "steer one")
			app:host_update({
				SayFinished = {
					run = first.run,
					request = first.request,
					error = "denied",
				},
			})
			t.equal(has_text(app, "denied", min_x), true, "failed steer shows error")

			app:click("composer-input")
			app:type("newer draft")
			click_button(app, "Restore to composer", min_x)
			t.equal(has_text(app, "denied", min_x), false, "recovered steer row disappears")

			app:take_events()
			app:click("composer-submit")
			local resent = app:take_events()
			local merged = nil
			for _, ev in ipairs(resent) do
				if ev.Say then
					merged = ev.Say
				end
			end
			assert(merged ~= nil, "expected Say after recovery")
			t.equal(merged.text, "newer draft\nsteer one", "restore appends without clobbering newer draft")

			-- Fail the resent steer and Dismiss it cleanly.
			app:host_update({
				SayFinished = {
					run = merged.run,
					request = merged.request,
					error = "timeout",
				},
			})
			t.equal(has_text(app, "timeout", min_x), true, "second failed steer shows error")
			click_button(app, "Dismiss", min_x)
			t.equal(has_text(app, "timeout", min_x), false, "dismissed steer disappears")

			-- Cancel active turn once; Cancelling state disables repeat cancel.
			app:take_events()
			click_button(app, "Cancel run", min_x)
			local cancel_events = app:take_events()
			t.equal(#cancel_events, 1, "cancel emits one Cancel event")
			assert(cancel_events[1].Cancel ~= nil, "expected Cancel event")
			t.equal(cancel_events[1].Cancel.run, "run-live")
			t.equal(has_text(app, "Cancelling…", min_x), true, "cancelling state is displayed")
			assert(find_button(app, "Cancel run", min_x) == nil, "cancel button disappears while cancelling")
			app:assert_layout_clean()
		end
	)
end

t.screen(
	"client_run_steer handles two runs with reversed completions and ended-run bars",
	function(app)
		app:desktop()
		setup_catalog(app)
		app:host_update({ History = json.decode("[]") })
		app:open("client-inbox")
		t.equal(app:root().owner.package, "heiko-default-root")

		app:seed_run({
			id = "run-a",
			title = "Alpha live",
			project = "proj-a",
			status = "running",
			inbox_status = "running",
			prompt = "Alpha work",
		})
		app:seed_run({
			id = "run-b",
			title = "Beta live",
			project = "proj-b",
			status = "running",
			inbox_status = "running",
			prompt = "Beta work",
		})

		click_button(app, "Alpha live")
		local say_a = send_steer(app, "run-a", "steer alpha")

		-- Switch to run-b and steer it.
		click_button(app, "Beta")
		click_button(app, "Beta live")
		local say_b = send_steer(app, "run-b", "steer beta")

		-- Reversed completions: beta succeeds, alpha fails; alpha failure must not leak onto beta.
		app:host_update({
			Steered = { run = say_b.run, text = say_b.text, request = say_b.request },
		})
		app:host_update({
			SayFinished = { run = say_a.run, request = say_a.request, error = "alpha denied" },
		})
		t.equal(has_text(app, "Queued · waiting for agent", 244), true)
		t.equal(has_text(app, "alpha denied", 244), false, "prior run failure must not appear on run-b")

		-- Landed ended bar navigates to parent run; New run navigates to NewRun.
		app:seed_run({
			id = "run-landed",
			title = "Landed child",
			project = "proj-a",
			ending = { Landed = { on = "run-a", changes = 1 } },
			inbox_status = "waiting",
			prompt = "Child work",
		})
		click_button(app, "Alpha")
		click_button(app, "Landed child")
		t.equal(has_text(app, "Landed on its parent. This run takes no more messages.", 244), true)
		click_button(app, "Open parent run", 244)
		app:assert_route('Run(RunId("run-a"))')
		app:assert_layout_clean()
	end
)

t.screen("client_run_steer preserves legacy native root opt-in boundary", function(app)
	app:desktop()
	app:open("run")
	t.equal(app:root().kind, "native", "legacy run screen stays on native root without opt-in")
end)
