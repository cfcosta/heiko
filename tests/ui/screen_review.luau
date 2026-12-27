-- Plan approval, pull requests.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

t.screen("review and ship draft shows commits and emits CreatePullRequest and Back to run", function(app)
	app:desktop()
	app:open("ship-draft")
	app:assert_text("Honor retry-after on 429 and 503")
	app:assert_text("heiko-agent (heiko/retry-after-3f2a91 -> main)")
	app:assert_text("feat(heiko-ai): honor retry-after on 429 and 503")
	app:assert_text("Draft")
	t.equal(ui.find_button(app, "Open pull request") ~= nil, true, "Open pull request button is visible")
	t.equal(ui.find_button(app, "Back to run") ~= nil, true, "Back to run button is visible")
	app:assert_layout_clean()

	app:take_events()
	ui.click_button(app, "Open pull request")
	local events = app:take_events()
	local created = nil
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.CreatePullRequest ~= nil then
			created = ev.CreatePullRequest
		end
	end
	t.equal(created ~= nil, true, "clicking Open pull request emits CreatePullRequest")
	t.equal(created.run, "retry-after", "CreatePullRequest targets the active run")
	t.equal(created.title, "Honor retry-after on 429 and 503", "CreatePullRequest carries PR title")

	ui.click_button(app, "Back to run")
	t.equal(app:route(), 'Run(RunId("retry-after"))', "Back to run returns to the run screen")
	app:assert_layout_clean()

	app:phone()
	app:open("ship-draft")
	t.equal(ui.find_button(app, "Open pull request") ~= nil, true, "Open pull request button is visible on phone")
	t.equal(ui.find_button(app, "Back to run") ~= nil, true, "Back to run button is visible on phone")
	app:assert_layout_clean()
end)

t.screen("opened pull request screen shows checks and opens GitHub URL", function(app)
	app:desktop()
	app:open("pr-opened")
	app:assert_text("Honor retry-after on 429 and 503")
	app:assert_text("Validation")
	app:assert_text("passed")
	t.equal(ui.find_button(app, "Open on GitHub") ~= nil, true, "Open on GitHub button is visible")
	t.equal(ui.find_button(app, "Back to run") ~= nil, true, "Back to run button is visible")
	app:assert_layout_clean()

	app:take_open_urls()
	ui.click_button(app, "Open on GitHub")
	local urls = app:take_open_urls()
	t.equal(#urls, 1, "clicking Open on GitHub queues one external URL")
	t.equal(
		urls[1],
		"https://github.com/cfcosta/heiko-agent/pull/142",
		"Open on GitHub pushes the PR URL"
	)

	ui.click_button(app, "Back to run")
	t.equal(app:route(), 'Run(RunId("retry-after"))', "Back to run returns to the run screen")
	app:assert_layout_clean()

	app:phone()
	app:open("pr-opened")
	t.equal(ui.find_button(app, "Open on GitHub") ~= nil, true, "Open on GitHub button is visible on phone")
	t.equal(ui.find_button(app, "Back to run") ~= nil, true, "Back to run button is visible on phone")
	app:assert_layout_clean()
end)

t.screen("pull request screens show branch context on desktop and phone", function(app)
	app:desktop()
	app:open("pr")
	app:assert_text("Review & ship")
	app:assert_layout_clean()

	app:open("pr-opened")
	app:assert_text("Review & ship")
	app:assert_layout_clean()

	app:open("inbox-pr")
	app:assert_layout_clean()

	-- Verify PR screens at phone width too.
	app:phone()
	app:open("pr")
	app:assert_text("Review & ship")
	app:assert_layout_clean()

	app:open("pr-opened")
	app:assert_text("Review & ship")
	app:assert_layout_clean()
end)
