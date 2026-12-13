-- Ported run header, status banners, review entry, and unavailable fallback.
local heiko = require("heiko")
local t = heiko.test

local function setup_catalog(app)
	app:seed_catalog({
		projects = {
			{ id = "proj-a", name = "Alpha" },
			{ id = "proj-b", name = "Beta" },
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

local function count_text(app, expected, min_x)
	local count = 0
	for _, el in ipairs(app:elements()) do
		if el.text == expected and (min_x == nil or el.x >= min_x) then
			count = count + 1
		end
	end
	return count
end

local function has_text(app, expected, min_x)
	return count_text(app, expected, min_x) > 0
end

t.screen("client_run_header updates title and review state, activates review, and ignores unrelated runs", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	-- Seed target run (done -> review eligible) and an unrelated run.
	app:seed_run({
		id = "run-a",
		title = "Initial alpha run",
		project = "proj-a",
		inbox_status = "waiting",
		prompt = "Long transcript prompt content",
	})
	app:seed_run({
		id = "run-b",
		title = "Unrelated beta run",
		project = "proj-a",
		inbox_status = "waiting",
		prompt = "Other prompt",
	})

	-- Open run-a via inbox preview -> Open the run.
	click_button(app, "Initial alpha run", 244)
	click_button(app, "Open the run", 244)
	app:assert_route('Run(RunId("run-a"))')
	t.equal(app:root().owner.package, "heiko-default-root")

	-- Branch and title render once in the main pane (no duplicate header from body).
	t.equal(count_text(app, "main", 244), 1, "branch renders once in client run header")
	t.equal(count_text(app, "Initial alpha run", 244), 1, "title renders once in client run header")
	t.equal(has_text(app, "Review & ship", 244), true, "finished run offers review")
	t.equal(has_text(app, "Ready for review", 244), true, "initial review stage is shown")
	app:assert_layout_clean()

	-- Unrelated run Titled update does not alter the displayed header.
	app:host_update({ Titled = { run = "run-b", title = "Changed unrelated run" } })
	t.equal(count_text(app, "Initial alpha run", 244), 1, "selected title stays unchanged")
	t.equal(has_text(app, "Changed unrelated run", 244), false, "unrelated title does not leak into header")

	-- Deliver Titled update and new PullRequest review state for the selected run.
	app:host_update({ Titled = { run = "run-a", title = "Titled header update" } })
	app:host_update({
		PullRequest = {
			run = "run-a",
			pr = {
				repo = "owner/proj-a",
				repo_name = "proj-a",
				head = "feat/header",
				base = "main",
				mergeable = true,
				summary = "1 file changed",
				title = "Titled header update",
				body = "Summary",
				commits = json.decode("[]"),
				draft = true,
				keep_pushing = false,
				state = "Draft",
			},
		},
	})
	t.equal(count_text(app, "Titled header update", 244), 1, "updated title renders once")
	t.equal(has_text(app, "Initial alpha run", 244), false, "prior title is gone")
	t.equal(has_text(app, "Review & ship", 244), true, "review entry stays eligible")
	t.equal(has_text(app, "Draft", 244), true, "new review stage is shown")
	app:assert_layout_clean()

	-- Activate Review & ship -> exact PullRequest route for run-a with no stray events.
	app:take_events()
	click_button(app, "Review & ship", 244)
	app:assert_route('PullRequest(RunId("run-a"))')
	t.equal(#app:take_events(), 0, "review navigation emits no stray workspace events")
end)

t.screen("client_run_header clears review on replacement or unavailability, supports Back, alerts, fork origin, and opt-in boundary", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	app:seed_run({
		id = "run-forked",
		title = "Forked work",
		project = "proj-a",
		forked_from = "run-root",
		inbox_status = "waiting",
		prompt = "Fork prompt",
	})
	click_button(app, "Forked work", 244)
	click_button(app, "Open the run", 244)
	app:assert_route('Run(RunId("run-forked"))')
	t.equal(has_text(app, "Forked from turn 1", 244), true, "fork origin renders in header")

	-- Deliver a run alert and dismiss it through the client binding.
	app:host_update({ Alert = { title = "Delivery warning", message = "Host unreachable" } })
	t.equal(has_text(app, "Delivery warning", 244), true, "run alert title renders")
	t.equal(has_text(app, "Host unreachable", 244), true, "run alert message renders")
	click_button(app, "Dismiss", 244)
	t.equal(has_text(app, "Delivery warning", 244), false, "dismissed alert disappears")

	-- Make review visible on a root run, then replace it with a running revision (ineligible for review).
	app:open("client-inbox")
	app:seed_run({
		id = "run-vanish",
		title = "Soon replaced run",
		project = "proj-a",
		inbox_status = "waiting",
		prompt = "Prompt",
	})
	click_button(app, "Soon replaced run", 244)
	click_button(app, "Open the run", 244)
	app:assert_route('Run(RunId("run-vanish"))')
	t.equal(has_text(app, "Review & ship", 244), true)

	app:seed_run({
		id = "run-vanish",
		title = "Replacement live run",
		project = "proj-a",
		prompt = "Running again",
	})
	t.equal(has_text(app, "Soon replaced run", 244), false, "no stale title after replacement")
	t.equal(count_text(app, "Replacement live run", 244), 1, "replacement title renders once")
	t.equal(has_text(app, "Review & ship", 244), false, "no review offer from prior revision")

	-- Move the run out of the active project so the selected run is unavailable.
	app:seed_run({
		id = "run-vanish",
		title = "Other project run",
		project = "proj-b",
		prompt = "Elsewhere",
	})
	t.equal(has_text(app, "Replacement live run", 244), false, "no stale title when unavailable")
	t.equal(has_text(app, "Other project run", 244), false, "foreign project run never leaks into header")
	t.equal(has_text(app, "Review & ship", 244), false, "no review offer when unavailable")
	t.equal(has_text(app, "Run not found", 244), true, "missing-run fallback renders")
	app:assert_layout_clean()

	-- Back navigation works from the missing-run fallback.
	click_button(app, "Back", 244)
	app:assert_route('Inbox { done: false, item: Some("inbox-run-vanish") }')
end)

t.screen("client_run_header preserves legacy opt-in boundary on native run screen", function(app)
	app:desktop()
	app:open("new")
	t.equal(app:root().kind, "native", "legacy screen stays on native root")
end)
