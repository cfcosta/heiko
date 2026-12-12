-- Plan approval, pull requests, landing, and branch comparison.
local heiko = require("heiko")
local t = heiko.test

t.screen("review and ship draft shows commits and emits CreatePullRequest and Back to run", function(app)
	app:desktop()
	app:open("ship-draft")
	app:assert_text("Honor retry-after on 429 and 503")
	app:assert_text("heiko-agent (heiko/retry-after-3f2a91 -> main)")
	app:assert_text("feat(heiko-ai): honor retry-after on 429 and 503")
	app:assert_text("Draft")
	app:assert_visible("ship-open")
	app:assert_visible("pr-back-run-btn")
	app:assert_layout_clean()

	app:take_events()
	app:click("ship-open")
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

	app:click("pr-back-run-btn")
	t.equal(app:route(), 'Run(RunId("retry-after"))', "Back to run returns to the run screen")
	app:assert_layout_clean()

	app:phone()
	app:open("ship-draft")
	app:assert_visible("ship-open")
	app:assert_visible("pr-back-run-btn")
	app:assert_layout_clean()
end)

t.screen("opened pull request screen shows checks and opens GitHub URL", function(app)
	app:desktop()
	app:open("pr-opened")
	app:assert_text("Honor retry-after on 429 and 503")
	app:assert_visible("ship-validation")
	app:assert_text("Checks")
	app:assert_text("passed")
	app:assert_visible("pr-github-btn")
	app:assert_visible("pr-back-run-btn")
	app:assert_layout_clean()

	app:take_open_urls()
	app:click("pr-github-btn")
	local urls = app:take_open_urls()
	t.equal(#urls, 1, "clicking Open on GitHub queues one external URL")
	t.equal(
		urls[1],
		"https://github.com/cfcosta/heiko-agent/pull/142",
		"Open on GitHub pushes the PR URL"
	)

	app:click("pr-back-run-btn")
	t.equal(app:route(), 'Run(RunId("retry-after"))', "Back to run returns to the run screen")
	app:assert_layout_clean()

	app:phone()
	app:open("pr-opened")
	app:assert_visible("pr-github-btn")
	app:assert_visible("pr-back-run-btn")
	app:assert_layout_clean()
end)

t.screen("plan screen approves plan via Say and navigates back to run", function(app)
	app:desktop()
	app:open("plan")
	app:assert_text("Plan")
	app:assert_visible("plan-approve-btn")
	app:assert_visible("plan-back-run-btn")
	app:assert_layout_clean()

	app:take_events()
	app:click("plan-approve-btn")
	local events = app:take_events()
	local said = nil
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.Say ~= nil then
			said = ev.Say
		end
	end
	t.equal(said ~= nil, true, "clicking Approve plan emits WorkspaceEvent::Say")
	t.equal(said.run, "retry-after", "Approve plan targets the active run")
	t.equal(
		said.text,
		"Approve the plan and proceed.",
		"Approve plan sends the approval message"
	)

	app:click("plan-back-run-btn")
	t.equal(app:route(), 'Run(RunId("retry-after"))', "Back to run returns to the run screen")
	app:assert_layout_clean()

	app:phone()
	app:open("plan")
	app:assert_visible("plan-approve-btn")
	app:assert_visible("plan-back-run-btn")
	app:assert_layout_clean()
end)

t.screen("compare screen renders Main and Fork cards and emits branch decision events", function(app)
	app:desktop()
	app:open("compare")
	app:assert_text("Main")
	app:assert_text("Fork")
	app:assert_visible("compare-keep-main")
	app:assert_visible("compare-keep-fork")
	app:assert_visible("compare-drop-fork")
	app:assert_layout_clean()

	app:take_events()
	app:click("compare-keep-main")
	local main_events = app:take_events()
	local kept_main = nil
	for _, ev in ipairs(main_events) do
		if type(ev) == "table" and ev.KeepBranch ~= nil then
			kept_main = ev.KeepBranch
		end
	end
	t.equal(kept_main ~= nil, true, "Keep main emits WorkspaceEvent::KeepBranch")
	t.equal(kept_main.run, "retry-after", "Keep main targets main_id")

	app:click("compare-keep-fork")
	local fork_events = app:take_events()
	local kept_fork = nil
	for _, ev in ipairs(fork_events) do
		if type(ev) == "table" and ev.KeepBranch ~= nil then
			kept_fork = ev.KeepBranch
		end
	end
	t.equal(kept_fork ~= nil, true, "Keep fork emits WorkspaceEvent::KeepBranch")
	t.equal(kept_fork.run ~= "retry-after", true, "Keep fork targets fork_id")

	app:click("compare-drop-fork")
	local drop_events = app:take_events()
	local dropped = nil
	for _, ev in ipairs(drop_events) do
		if type(ev) == "table" and ev.DropChild ~= nil then
			dropped = ev.DropChild
		end
	end
	t.equal(dropped ~= nil, true, "Drop fork emits WorkspaceEvent::DropChild")
	t.equal(dropped.run, kept_fork.run, "Drop fork targets fork_id")
	app:assert_layout_clean()

	app:phone()
	app:open("compare")
	app:assert_visible("compare-keep-main")
	app:assert_visible("compare-keep-fork")
	app:assert_visible("compare-drop-fork")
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
