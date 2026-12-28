local fixtures = require("fixtures")
-- Ported run header, status banners, review entry, and unavailable fallback.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local function setup_catalog(app)
	app:seed_catalog({
		projects = {
			{ id = "personal", name = "Alpha" },
			{ id = fixtures.scope("beta"), name = "Beta" },
		},
		repos = { { id = "alpha-code", name = "alpha" } },
	})
end
local click_button, count_text, has_text = ui.click_button, ui.count_text, ui.has_text

-- The run title is drawn exactly twice in the main pane: once as text in
-- the run header and once as the heading above the transcript messages.
-- A second copy of either one is a duplicated header.
local function assert_title_once(app, title, message)
	local in_header, above_transcript, other = 0, 0, 0
	for _, el in ipairs(app:elements()) do
		if el.text == title and el.x >= 244 then
			if el.kind == "text" then
				in_header += 1
			elseif el.kind == "heading" then
				above_transcript += 1
			else
				other += 1
			end
		end
	end
	t.equal(in_header, 1, message)
	t.equal(above_transcript, 1, message .. " (transcript heading)")
	t.equal(other, 0, message .. " (no other copy)")
end

t.screen("client_run_header updates title and review state, activates review, and ignores unrelated runs", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	-- Seed target run (done -> review eligible) and an unrelated run.
	app:seed_run({
		id = "run-b",
		title = "Unrelated beta run",
		project = "personal",
		checkout = "alpha-code",
		inbox_status = "waiting",
		prompt = "Other prompt",
	})
	app:seed_run({
		id = "run-a",
		title = "Initial alpha run",
		project = "personal",
		checkout = "alpha-code",
		inbox_status = "waiting",
		prompt = "Long transcript prompt content",
	})

	-- Open run-a via inbox preview -> Open the run.
	click_button(app, "Initial alpha run", 244)
	click_button(app, "Open the run", 244)
	app:assert_route('Run(RunId("run-a"))')
	t.equal(app:root().owner.package, "heiko-default-root")

	-- Owner and title render once in the main pane (no duplicate header from body).
	t.equal(count_text(app, "Alpha", 244), 1, "owner renders once in client run header")
	assert_title_once(app, "Initial alpha run", "title renders once in client run header")
	t.equal(has_text(app, "Push", 244), true, "finished run offers review")
	t.equal(has_text(app, "Ready for review", 244), true, "initial review stage is shown")
	app:assert_layout_clean()

	-- Unrelated run Titled update does not alter the displayed header.
	app:host_update({ Titled = { run = "run-b", title = "Changed unrelated run" } })
	assert_title_once(app, "Initial alpha run", "selected title stays unchanged")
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
	assert_title_once(app, "Titled header update", "updated title renders once")
	t.equal(has_text(app, "Initial alpha run", 244), false, "prior title is gone")
	t.equal(has_text(app, "Push", 244), true, "review entry stays eligible")
	t.equal(has_text(app, "Draft", 244), true, "new review stage is shown")
	app:assert_layout_clean()

	-- Activate Push -> exact PullRequest route for run-a with no stray events.
	app:take_events()
	click_button(app, "Push", 244)
	app:assert_route('PullRequest(RunId("run-a"))')
	t.equal(#app:take_events(), 0, "review navigation emits no stray workspace events")
end)

t.screen("client_run_header clears review on replacement or unavailability, supports Back, alerts, and opt-in boundary", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	app:seed_run({
		id = "run-waiting",
		title = "Waiting work",
		project = "personal",
		checkout = "alpha-code",
		inbox_status = "waiting",
		prompt = "Waiting prompt",
	})
	click_button(app, "Waiting work", 244)
	click_button(app, "Open the run", 244)
	app:assert_route('Run(RunId("run-waiting"))')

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
		project = "personal",
		checkout = "alpha-code",
		inbox_status = "waiting",
		prompt = "Prompt",
	})
	click_button(app, "Soon replaced run", 244)
	click_button(app, "Open the run", 244)
	app:assert_route('Run(RunId("run-vanish"))')
	t.equal(has_text(app, "Push", 244), true)

	app:seed_run({
		id = "run-vanish",
		title = "Replacement live run",
		project = "personal",
		checkout = "alpha-code",
		prompt = "Running again",
	})
	t.equal(has_text(app, "Soon replaced run", 244), false, "no stale title after replacement")
	assert_title_once(app, "Replacement live run", "replacement title renders once")
	t.equal(has_text(app, "Push", 244), false, "no review offer from prior revision")

	-- Move the run out of the active project so the selected run is unavailable.
	app:seed_run({
		id = "run-vanish",
		title = "Other project run",
		project = fixtures.scope("beta"),
		prompt = "Elsewhere",
	})
	t.equal(has_text(app, "Replacement live run", 244), false, "no stale title when unavailable")
	t.equal(has_text(app, "Other project run", 244), false, "foreign project run never leaks into header")
	t.equal(has_text(app, "Push", 244), false, "no review offer when unavailable")
	t.equal(has_text(app, "Run not found", 244), true, "missing-run fallback renders")
	app:assert_layout_clean()

	-- Back navigation works from the missing-run fallback.
	click_button(app, "Back", 244)
	app:assert_route('Inbox { done: false, item: Some("inbox-run-vanish") }')
end)

t.screen("client_run_header opens directly on bundled client root", function(app)
	app:desktop()
	app:open("new")
	ui.assert_default_root(app)
	app:assert_layout_clean()
end)
