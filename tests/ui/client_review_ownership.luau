local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

local function assert_no_legacy_body_when_luau(app)
	local root = app:root()
	if root.kind == "luau" then
		t.equal(root.owner.package, "heiko-default-root", "packaged root owns review")
		t.equal(root.body_adapter, false, "review route must not use legacy-root-body")
	end
end

t.screen("client_review_ownership_pr_draft_open_retry_merge", function(app)
	app:desktop()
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

	-- By button: the step header also shows the word "Merge".
	ui.click_button(app, "Merge", 244)
	local merge_events = ui.events(app, "MergePullRequest")
	t.equal(#merge_events, 1, "Merge emits one MergePullRequest")
	assert_no_legacy_body_when_luau(app)
end)
