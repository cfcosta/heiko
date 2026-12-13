-- Ported turn checkpoints, fork retry/edit/dismiss recovery, and stale-reply guards.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

local function setup_catalog(app)
	app:seed_catalog({
		projects = {
			{ id = "proj-a", name = "Alpha" },
		},
	})
end

local function has_button(app, label, min_x)
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == label and (min_x == nil or el.x >= min_x) then
			return true
		end
	end
	return false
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

local function stream_turn(app, run_id, turn, reply)
	app:run_event({
		TextDelta = {
			run = run_id,
			delta = reply,
		},
	})
	app:run_event({
		TurnEnd = {
			run = run_id,
			turn = turn,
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
end

local function announce_child(app, child_id, parent_id, request, prompt)
	app:seed_run({
		id = child_id,
		title = "Fork " .. child_id,
		forked_from = parent_id,
		request = request,
		project = "proj-a",
		prompt = prompt,
	})
end

t.screen("client_run_fork forks historical turn, follows child when idle, and stays on parent when typing or navigated away", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	app:seed_run({
		id = "run-parent",
		title = "Parent run",
		project = "proj-a",
		inbox_status = "waiting",
		prompt = "Initial prompt",
	})
	click_button(app, "Parent run", 244)
	click_button(app, "Open the run", 244)
	app:assert_route('Run(RunId("run-parent"))')
	t.equal(app:root().owner.package, "heiko-default-root")

	stream_turn(app, "run-parent", 1, "First reply")
	stream_turn(app, "run-parent", 2, "Second reply")
	t.equal(has_text(app, "Turn 1 ended", 244), true)
	t.equal(has_button(app, "Fork from turn 1", 244), true)
	t.equal(has_text(app, "Turn 2 ended", 244), true)
	t.equal(has_button(app, "Fork from turn 2", 244), true)
	app:assert_layout_clean()

	-- 1. Fork turn 1 while idle -> follows child run.
	app:take_events()
	ui.click(app, "composer-input")
	app:type("inspect index")
	click_button(app, "Fork from turn 1", 244)
	local forks = ui.events(app, "Fork")
	t.equal(#forks, 1, "single Fork event emitted")
	local first = forks[1]
	t.equal(first.run, "run-parent")
	t.equal(first.turn, 1)
	t.equal(first.prompt, "inspect index")
	t.equal(type(first.request), "string")
	t.equal(has_text(app, "Forking…", 244), true)
	t.equal(has_button(app, "Fork from turn 1", 244), false)

	announce_child(app, "child-idle", "run-parent", first.request, first.prompt)
	app:assert_route('Run(RunId("child-idle"))')
	app:assert_layout_clean()

	-- 2. Return to parent, fork turn 2, and keep typing -> stays on parent.
	click_button(app, "Parent run")
	app:assert_route('Run(RunId("run-parent"))')
	app:take_events()
	click_button(app, "Fork from turn 2", 244)
	local second_forks = ui.events(app, "Fork")
	t.equal(#second_forks, 1)
	local second = second_forks[1]
	t.equal(second.turn, 2)

	ui.click(app, "composer-input")
	app:type("stay on parent")
	announce_child(app, "child-typing", "run-parent", second.request, second.prompt)
	app:assert_route('Run(RunId("run-parent"))')
	app:assert_text("stay on parent")

	-- 3. Fork turn 1 and navigate away -> child arrival does not steal focus.
	app:take_events()
	click_button(app, "Fork from turn 1", 244)
	local third_forks = ui.events(app, "Fork")
	t.equal(#third_forks, 1)
	local third = third_forks[1]
	click_button(app, "History")
	app:assert_route("History")
	announce_child(app, "child-away", "run-parent", third.request, third.prompt)
	app:assert_route("History")
end)

t.screen("client_run_fork retries failed fork with original prompt, edits draft, and dismisses cleanly", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	app:seed_run({
		id = "run-retry",
		title = "Retry run",
		project = "proj-a",
		inbox_status = "waiting",
		prompt = "Initial retry prompt",
	})
	click_button(app, "Retry run", 244)
	click_button(app, "Open the run", 244)
	app:assert_route('Run(RunId("run-retry"))')
	stream_turn(app, "run-retry", 1, "Turn 1 reply")

	-- Fork with original prompt, then type a newer parent draft before failure.
	app:take_events()
	ui.click(app, "composer-input")
	app:type("original fork prompt")
	click_button(app, "Fork from turn 1", 244)
	local forks = ui.events(app, "Fork")
	t.equal(#forks, 1)
	local first = forks[1]

	ui.click(app, "composer-input")
	app:type("newer parent draft")
	app:host_update({ LaunchFailed = { request = first.request, error = "offline" } })
	t.equal(has_text(app, "Could not fork the run", 244), true)
	t.equal(has_text(app, "offline", 244), true)
	t.equal(has_text(app, "original fork prompt", 244), true)
	t.equal(has_button(app, "Retry", 244), true)
	t.equal(has_button(app, "Edit draft", 244), true)
	t.equal(has_button(app, "Dismiss", 244), true)
	app:assert_layout_clean()

	-- Retry generates a fresh request ID and keeps focus on parent when user typed.
	app:take_events()
	click_button(app, "Retry", 244)
	local retries = ui.events(app, "Fork")
	t.equal(#retries, 1)
	local retried = retries[1]
	t.equal(retried.request == first.request, false, "retry generates fresh request ID")
	t.equal(retried.run, "run-retry")
	t.equal(retried.turn, 1)
	t.equal(retried.prompt, "original fork prompt")

	-- Fail the retry and edit draft -> preserves newer parent draft alongside recovered prompt.
	app:host_update({ LaunchFailed = { request = retried.request, error = "still offline" } })
	t.equal(has_button(app, "Edit draft", 244), true)
	click_button(app, "Edit draft", 244)
	t.equal(has_text(app, "Could not fork the run", 244), false)
	app:take_events()
	ui.click(app, "composer-submit")
	local sent = ui.events(app, "Say")
	t.equal(#sent, 1)
	t.equal(sent[1].text, "newer parent draft\n\noriginal fork prompt")

	-- Empty-prompt failure hides Edit draft and Dismiss restores checkpoint cleanly.
	app:take_events()
	click_button(app, "Fork from turn 1", 244)
	local empty_forks = ui.events(app, "Fork")
	t.equal(#empty_forks, 1)
	app:host_update({ LaunchFailed = { request = empty_forks[1].request, error = "rejected" } })
	t.equal(has_text(app, "Could not fork the run", 244), true)
	t.equal(has_button(app, "Edit draft", 244), false)
	click_button(app, "Dismiss", 244)
	t.equal(has_text(app, "Could not fork the run", 244), false)
	t.equal(has_button(app, "Fork from turn 1", 244), true)
end)

t.screen("client_run_fork rejects reordered checkpoints, dismissed replies, and out-of-order child announcements", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	app:seed_run({
		id = "run-guard",
		title = "Guard run",
		project = "proj-a",
		inbox_status = "waiting",
		prompt = "Initial guard prompt",
	})
	click_button(app, "Guard run", 244)
	click_button(app, "Open the run", 244)
	app:assert_route('Run(RunId("run-guard"))')
	stream_turn(app, "run-guard", 1, "Turn one")
	stream_turn(app, "run-guard", 2, "Turn two")

	-- Out-of-order peer child and peer failure cannot hijack a live pending fork.
	app:take_events()
	click_button(app, "Fork from turn 1", 244)
	local forks = ui.events(app, "Fork")
	t.equal(#forks, 1)
	local live = forks[1]

	announce_child(app, "peer-child", "run-guard", "peer-request", "")
	app:assert_route('Run(RunId("run-guard"))')
	app:host_update({ LaunchFailed = { request = "peer-request", error = "peer error" } })
	t.equal(has_text(app, "Could not fork the run", 244), false)

	-- Dismissed failure cannot later steal focus if a late child reply arrives.
	app:host_update({ LaunchFailed = { request = live.request, error = "timed out" } })
	t.equal(has_text(app, "Could not fork the run", 244), true)
	click_button(app, "Dismiss", 244)
	t.equal(has_text(app, "Could not fork the run", 244), false)
	announce_child(app, "late-dismissed-child", "run-guard", live.request, "")
	app:assert_route('Run(RunId("run-guard"))')

	-- Re-seeded run with turns in reverse order still forks the exact requested turn.
	app:seed_run({
		id = "run-guard",
		title = "Guard run",
		project = "proj-a",
		inbox_status = "waiting",
		prompt = "Reordered run",
	})
	stream_turn(app, "run-guard", 2, "Turn two first")
	stream_turn(app, "run-guard", 1, "Turn one second")
	app:take_events()
	click_button(app, "Fork from turn 2", 244)
	local after_reorder = ui.events(app, "Fork")
	t.equal(#after_reorder, 1)
	t.equal(after_reorder[1].turn, 2)
	app:assert_layout_clean()
end)
