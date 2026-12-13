-- Milestone gate (#410): Plan, Compare, and Review & Ship owned by the Luau root
-- with zero legacy-root-body fallback across desktop and phone.
-- Portable across both native and packaged roots (--screen-root-matrix native,packaged).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

local function assert_no_legacy_body_when_luau(app)
	local root = app:root()
	if root.kind == "luau" then
		t.equal(root.owner.package, "heiko-default-root", "packaged root owns plan/compare/review")
		t.equal(root.body_adapter, false, "plan/compare/review route must not use legacy-root-body")
	end
end

t.screen("client_review_ownership_plan_compare_pr_draft_open_retry_merge", function(app)
	-- 1. Plan approval on desktop.
	app:desktop()
	app:open("plan")
	app:take_events()
	app:assert_route('Plan(RunId("retry-after"))')
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	app:click("Approve plan")
	local say_events = ui.events(app, "Say")
	t.equal(#say_events, 1, "Approve plan emits exactly one Say event")
	t.equal(say_events[1].run, "retry-after", "Say targets exact run")
	t.equal(say_events[1].text, "Approve the plan and proceed.", "Say uses host-owned approval message")
	assert_no_legacy_body_when_luau(app)

	-- 2. Two-branch Compare decision (Keep main / Keep fork).
	app:open("compare")
	app:take_events()
	app:assert_route('Compare { main: RunId("retry-after"), fork: RunId("backoff") }')
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	app:click("Keep main")
	local main_events = ui.events(app, "KeepBranch")
	t.equal(#main_events, 1, "Keep main emits one KeepBranch")
	t.equal(main_events[1].run, "retry-after", "Keep main targets exact main_id")

	app:click("Keep fork")
	local fork_events = ui.events(app, "KeepBranch")
	t.equal(#fork_events, 1, "Keep fork emits one KeepBranch")
	t.equal(fork_events[1].run, "backoff", "Keep fork targets exact fork_id")
	assert_no_legacy_body_when_luau(app)

	-- 3. Review & Ship draft -> Open pull request.
	app:open("ship-draft")
	app:take_events()
	app:assert_route('PullRequest(RunId("retry-after"))')
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	app:click("Open pull request")
	local create_events = ui.events(app, "CreatePullRequest")
	t.equal(#create_events, 1, "Open pull request emits one CreatePullRequest")
	assert_no_legacy_body_when_luau(app)

	-- 4. Review & Ship ready -> Merge.
	app:open("ship-ready")
	app:take_events()
	app:assert_route('PullRequest(RunId("retry-after"))')
	assert_no_legacy_body_when_luau(app)
	app:assert_layout_clean()

	app:click("Merge")
	local merge_events = ui.events(app, "MergePullRequest")
	t.equal(#merge_events, 1, "Merge emits one MergePullRequest")
	assert_no_legacy_body_when_luau(app)
end)
