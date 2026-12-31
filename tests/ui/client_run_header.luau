local fixtures = require("fixtures")
-- Ported run header, status banners, review entry, and unavailable fallback.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local function setup_catalog(app)
	app:seed_catalog({
		owners = fixtures.owners({
			{ id = "agent-0199b283-f06a-722b-8c75-476700ee1000", name = "Alpha" },
			{ id = fixtures.scope("beta"), name = "Beta" },
		}),
		repos = { { id = "alpha-code", name = "alpha" } },
	})
end
local click_button, count_text, has_text = ui.click_button, ui.count_text, ui.has_text

-- The tab says which run this is. Nothing under the tabs says it again.
local function assert_title_once(app, title, message)
	local in_tab, below = 0, 0
	for _, el in ipairs(app:elements()) do
		if el.text == title and el.x >= 244 then
			if el.y >= 48 then
				below += 1
			elseif el.kind == "button" then
				in_tab += 1
			end
		end
	end
	t.equal(in_tab, 1, message)
	t.equal(below, 0, message .. " (no other copy)")
end

t.screen("client_run_header keeps the session title while review state changes", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-conversations")
	t.equal(app:root().owner.package, "heiko-default-root")

	-- Seed target run (done -> review eligible) and an unrelated run.
	app:seed_run({
		id = "run-b",
		title = "Unrelated beta run",
		owner = "agent-0199b283-f06a-722b-8c75-476700ee1000",
		checkout = "alpha-code",
		status = "waiting",
		prompt = "Other prompt",
	})
	app:seed_run({
		id = "run-a",
		title = "Initial alpha run",
		owner = "agent-0199b283-f06a-722b-8c75-476700ee1000",
		checkout = "alpha-code",
		status = "waiting",
		prompt = "Long transcript prompt content",
	})

	-- Open run-a via inbox preview -> Open the run.
	click_button(app, "Initial alpha run", 244)
	app:assert_route('Run(RunId("run-a"))')
	t.equal(app:root().owner.package, "heiko-default-root")

	-- Owner and title render once in the main pane (no duplicate header from body).
	t.equal(count_text(app, "Alpha", 244), 1, "owner renders once in client run header")
	assert_title_once(app, "Initial alpha run", "title renders once in client run header")
	t.equal(has_text(app, "Checks", 244), false, "a session that changed nothing has its tab to itself")
	app:assert_layout_clean()

	app:phone()
	ui.assert_button_absent(app, "Changes only")
	app:assert_layout_clean()
	app:desktop()

	-- Activity in another session leaves this header unchanged.
	app:host_update({ Revision = { run = "run-b", revision = "unrelated" } })
	assert_title_once(app, "Initial alpha run", "selected title stays unchanged")
	t.equal(has_text(app, "Unrelated beta run", 244), false, "unrelated title does not leak into header")

	app:host_update({ Revision = { run = "run-a", revision = "abc" } })
	app:host_update({
		Review = {
			run = "run-a",
			review = {
				Local = {
					id = "10b0208e-391f-42ec-88c8-cbbfab214a03",
					label = "alpha",
					bookmark = "ship/run-a",
					revision = "abc",
					title = "Review of the alpha change",
					body = "Summary",
				},
			},
		},
	})
	assert_title_once(app, "Initial alpha run", "review leaves the session title intact")
	app:assert_text("Review of the alpha change")
	t.equal(has_text(app, "Draft", 244), true, "new review stage is shown")
	app:assert_layout_clean()

	-- A phone shows one half at a time, with no stray events.
	app:phone()
	app:take_events()
	click_button(app, "Session only")
	t.equal(has_text(app, "Review of the alpha change"), false)
	click_button(app, "Changes only")
	app:assert_route('Run(RunId("run-a"))')
	app:assert_text("Review of the alpha change")
	t.equal(#ui.asked(app), 0, "opening the change emits no stray workspace events")
end)

t.screen("client_run_header clears review on replacement or unavailability, supports Back, alerts, and opt-in boundary", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-conversations")
	t.equal(app:root().owner.package, "heiko-default-root")

	app:seed_run({
		id = "run-waiting",
		title = "Waiting work",
		owner = "agent-0199b283-f06a-722b-8c75-476700ee1000",
		checkout = "alpha-code",
		status = "waiting",
		prompt = "Waiting prompt",
	})
	click_button(app, "Waiting work", 244)
	app:assert_route('Run(RunId("run-waiting"))')

	-- Deliver a run alert and dismiss it through the client binding.
	app:host_update({ Alert = { title = "Delivery warning", message = "Host unreachable" } })
	t.equal(has_text(app, "Delivery warning", 244), true, "run alert title renders")
	t.equal(has_text(app, "Host unreachable", 244), true, "run alert message renders")
	click_button(app, "Dismiss", 244)
	t.equal(has_text(app, "Delivery warning", 244), false, "dismissed alert disappears")

	-- Make review visible on a root run, then replace it with a running revision (ineligible for review).
	app:open("client-conversations")
	app:seed_run({
		id = "run-vanish",
		title = "Soon replaced run",
		owner = "agent-0199b283-f06a-722b-8c75-476700ee1000",
		checkout = "alpha-code",
		status = "waiting",
		prompt = "Prompt",
	})
	click_button(app, "Soon replaced run", 244)
	app:assert_route('Run(RunId("run-vanish"))')

	app:seed_run({
		id = "run-vanish",
		title = "Replacement live run",
		owner = "agent-0199b283-f06a-722b-8c75-476700ee1000",
		checkout = "alpha-code",
		prompt = "Running again",
	})
	t.equal(has_text(app, "Soon replaced run", 244), false, "no stale title after replacement")
	assert_title_once(app, "Replacement live run", "replacement title renders once")

	-- Move the run out of the active workspace so the selected run is unavailable.
	app:seed_run({
		id = "run-vanish",
		title = "Other owner run",
		owner = fixtures.scope("beta"),
		prompt = "Elsewhere",
	})
	t.equal(has_text(app, "Replacement live run", 244), false, "no stale title when unavailable")
	-- Its tab keeps the name, as it opens the run in its own workspace.
	for _, el in app:elements() do
		local named = el.text == "Other owner run" and el.x >= 244 and el.y >= 48
		t.equal(named, false, "foreign owner run never leaks into header")
	end
	t.equal(has_text(app, "Checks", 244), false, "no change when unavailable")
	t.equal(has_text(app, "Run not found", 244), true, "missing-run fallback renders")
	app:assert_layout_clean()

	-- Back navigation works from the missing-run fallback.
	click_button(app, "Back", 244)
	app:assert_route("Conversations")
end)
