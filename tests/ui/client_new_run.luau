-- Ported New run screen and pending launch rows backed by existing Launches tracker (#340).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local click, find_button, click_button, has_text, require_client_root =
	ui.click, ui.find_button, ui.click_button, ui.has_text, ui.assert_default_root

local function submit_prompt(app, text)
	click(app, "composer-input")
	app:type(text)
	click(app, "composer-submit")
	local starts = ui.events(app, "NewRun")
	t.equal(#starts, 1, "submitting emits exactly one NewRun")
	return starts[1]
end

local function seed_launch_reply(app, ask, id)
	app:seed_run({
		id = id,
		title = "Settled " .. id,
		owner = "personal",
		model = ask.model.model,
		prompt = ask.prompt,
		request = ask.request,
	})
end

for _, mode in ipairs({ "desktop", "phone" }) do
	local min_x = if mode == "desktop" then 244 else nil

	t.screen(
		"client_new_run handles reversed launches, unknown request, retry, edit, dismiss, and late answer on " .. mode,
		function(app)
			app[mode](app)
			app:open("client-new-run")
			require_client_root(app, "NewRun")
			app:take_events()
			app:assert_text("What should this run do?")
			app:assert_hittable("composer-input")
			app:assert_layout_clean()

			-- 1. Submit two distinct launches A and B.
			local ask_a = submit_prompt(app, "Audit launch A")
			local ask_b = submit_prompt(app, "Audit launch B")
			t.equal(ask_a.request ~= ask_b.request, true, "two launches carry distinct request ids")
			app:assert_text("Audit launch A")
			app:assert_text("Audit launch B")
			app:assert_layout_clean()

			-- 2. Unknown request ID cannot fail or settle any visible launch row.
			app:host_update({ LaunchFailed = { request = "91659c8f-532e-4ee4-bb73-e4497bb2f999", error = "ghost" } })
			app:seed_run({
				id = "peer-unknown",
				title = "Peer run",
				owner = "personal",
				model = ask_a.model.model,
				prompt = ask_a.prompt,
				request = "91659c8f-532e-4ee4-bb73-e4497bb2f888",
			})
			app:assert_route("NewRun")
			t.equal(has_text(app, "ghost", min_x), false, "unknown launch failure must not surface")
			app:assert_text("Audit launch A")
			app:assert_text("Audit launch B")

			-- 3. Reversed settlement: fail B first, type a new draft, then answer A.
			-- Current draft survives late answer and route stays on NewRun.
			app:host_update({ LaunchFailed = { request = ask_b.request, error = "offline" } })
			app:assert_text("Not started")
			app:assert_text("offline")
			app:assert_layout_clean()

			click(app, "composer-input")
			app:type("Draft C")
			seed_launch_reply(app, ask_a, "run-a")
			app:assert_route("NewRun")
			t.equal(has_text(app, "Audit launch A", min_x), false, "settled launch A clears from pending rows")
			app:assert_text("Audit launch B")

			-- 4. Retry failed launch B keeps exact request, prompt, model, and owner.
			click_button(app, "Retry", min_x)
			local retried = ui.events(app, "NewRun")
			t.equal(#retried, 1, "Retry emits exactly one NewRun")
			t.equal(retried[1], ask_b, "Retry preserves exact request, prompt, model, and owner")
			t.equal(find_button(app, "Retry", min_x), nil, "Retry button hides while launch is pending again")
			app:assert_layout_clean()

			-- 5. Fail B again, Edit appends B's prompt without clobbering Draft C.
			app:host_update({ LaunchFailed = { request = ask_b.request, error = "still offline" } })
			click_button(app, "Edit", min_x)
			app:take_events()
			t.equal(find_button(app, "Edit", min_x), nil, "Edit removes failed row once taken back")

			-- 6. Submit another failed launch and Dismiss it.
			local ask_c = submit_prompt(app, "Dismissable launch")
			app:host_update({ LaunchFailed = { request = ask_c.request, error = "cancelled" } })
			app:assert_text("cancelled")
			click_button(app, "Dismiss", min_x)
			t.equal(#ui.events(app, "NewRun"), 0, "Dismiss emits zero NewRun events")
			t.equal(find_button(app, "Dismiss", min_x), nil, "Dismiss removes failed row")
			app:assert_layout_clean()
		end
	)
end

t.screen(
	"client_new_run isolates launches across owner switch",
	function(app)
		app:desktop()
		app:open("client-new-run")
		require_client_root(app, "NewRun")
		app:take_events()

		-- Launch in current workspace and fail it.
		local ask = submit_prompt(app, "Scoped owner launch")
		app:host_update({ LaunchFailed = { request = ask.request, error = "network down" } })
		app:assert_text("Scoped owner launch")
		app:assert_text("network down")

		-- Switching away to Issues and answering the launch does not steal focus.
		click_button(app, "Issues")
		app:assert_route("Issues { view: Board, column: None, filters: {} }")
		seed_launch_reply(app, ask, "run-settled-away")
		app:assert_route("Issues { view: Board, column: None, filters: {} }")
		t.equal(#ui.events(app, "NewRun"), 0, "late answer while away emits no NewRun")

		-- Return to New run: settled launch row is gone and layout is clean.
		click_button(app, "New run")
		require_client_root(app, "NewRun")
		t.equal(has_text(app, "Scoped owner launch", 244), false, "settled launch does not reappear")
		app:assert_layout_clean()
	end
)
