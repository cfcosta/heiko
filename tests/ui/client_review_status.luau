-- Review one change on either device. Only a current, admitted action
-- can emit a mutation. In particular no prefix substitutes for a full ID.
local t = require("heiko").test
local ui = require("ui")
local run = "retry-after"
local head = "3f2a91c0d4e18b7a6c55e0f3b2d19a8c7e6f5041"

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("review follows the checkout on " .. mode, function(app)
		app[mode](app)
		for _, entry in ipairs({
			{ "ship-review", "Ready for review", "Prepare review" },
			{ "ship-local", "Local bookmark", "Save bookmark" },
			{ "ship-draft", "Draft", "Open pull request" },
			{ "ship-outdated", "Draft out of date", "Rewrite draft" },
			{ "ship-stale", "In review", "Open on GitHub" },
			{ "ship-ready", "Ready to merge", "Merge pull request" },
		}) do
			app:open(entry[1])
			ui.assert_default_root(app)
			app:assert_text(entry[2])
			local button = assert(ui.find_button(app, entry[3]), entry[3])
			app:assert_hittable(button.id)
			t.equal(ui.find_button(app, "Open pull request") ~= nil, entry[1] == "ship-draft")
			t.equal(ui.find_button(app, "Merge pull request") ~= nil, entry[1] == "ship-ready")
			app:assert_layout_clean()
			t.equal(#app:take_events(), 0)
		end
	end)

	t.screen("save one local bookmark on " .. mode, function(app)
		app[mode](app)
		app:open("ship-local")
		app:take_events()
		ui.click_button(app, "Save bookmark")
		local events = ui.events(app, "Publish")
		t.equal(#events, 1)
		local id = assert(events[1].request.Bookmark)
		t.equal(events[1].run, run)
		t.equal(ui.find_button(app, "Save bookmark"), nil)
		app:host_update({
			Review = {
				run = run,
				review = {
					Bookmarked = {
						id = id,
						title = "Saved change",
						body = "Local only",
						label = "notes",
						bookmark = "ship/retry-after",
						revision = head,
					},
				},
			},
		})
		app:assert_text("Bookmark saved")
		t.equal(ui.find_button(app, "Open on GitHub"), nil)
		t.equal(ui.find_button(app, "Merge pull request"), nil)
		t.equal(ui.find_button(app, "Save bookmark"), nil)
		app:assert_layout_clean()
		ui.click_button(app, "Back to run")
		app:assert_route('Run(RunId("retry-after"))')
	end)
end

t.screen("a stale title cannot recreate a saved submission", function(app)
	app:desktop()
	app:open("ship-draft")
	app:click("pr-title")
	app:type(" edited")
	app:click("pr-body")
	app:type(" Evidence")
	app:phone()
	app:take_events()
	ui.click_button(app, "Open pull request")
	local sent = ui.events(app, "Publish")
	t.equal(#sent, 1)
	local submitted = sent[1].request.Open
	assert(string.find(submitted.title, "edited", 1, true))
	assert(string.find(submitted.body, "Evidence", 1, true))
	t.equal(ui.find_button(app, "Open pull request"), nil)
	local saved = {
		id = submitted.id, label = "api", repo = "org/api",
		branch = "change", base = "main", onto = "base", revision = head,
		title = submitted.title, body = submitted.body,
		summary = "Summary", commits = array({}),
		draft = submitted.draft, keep_pushing = submitted.keep_pushing,
	}
	app:host_update({ Review = { run = run, review = { Publishing = saved } } })
	t.equal(ui.find_button(app, "Resume submission"), nil)
	app:host_update({ ShipFailed = { run = run, error = "Connection lost" } })
	app:assert_text("Connection lost")
	t.equal(ui.find_button(app, "Rewrite draft"), nil)
	t.equal(ui.find_button(app, "Open pull request"), nil)
	ui.click_button(app, "Resume submission")
	t.equal(ui.events(app, "Publish"), { {run = run, request = {Reconcile = submitted.id}} })
end)

t.screen("merge names the full head checked by the forge", function(app)
	app:desktop()
	app:open("ship-ready")
	app:take_events()
	ui.click_button(app, "Merge pull request")
	local events = ui.events(app, "MergePullRequest")
	t.equal(#events, 1)
	local target = events[1].target
	t.equal(target.number, 142)
	t.equal(target.head, "5b7c1d9e3f2a4b6c8d0e1f2a3b4c5d6e7f8a9b0c")
	local pull = {
		proposal = {
			id = target.id, label = "api", repo = "org/api",
			branch = "change", base = "main", onto = "base", revision = head,
			title = "Change", body = "", summary = "", commits = array({}),
			draft = false, keep_pushing = true,
		},
		pull = { number = 142, url = "javascript:bad" },
		revision = head, pushed = target.head,
		head = string.sub(target.head, 1, 8) .. string.rep("a", 32),
		state = { Open = {
			draft = false, checks = "passed", review = "approved", mergeable = true, checks_on = target.head,
		} },
	}
	local update = { Review = { run = run, review = { Pull = pull } } }
	app:host_update({ ShipFailed = {run = run, error = "changed head"} })
	app:host_update(update)
	t.equal(ui.find_button(app, "Open on GitHub"), nil)
	t.equal(ui.find_button(app, "Merge pull request"), nil)
	pull.state.Open.checks_on = pull.head
	app:host_update(update)
	assert(ui.find_button(app, "Merge pull request"))
	app:host_update({ Revision = {run = run, revision = "new local revision"} })
	t.equal(ui.find_button(app, "Merge pull request"), nil)
	app:host_update({ Revision = {run = run, revision = head} })
	ui.click_button(app, "Merge pull request")
	t.equal(ui.events(app, "MergePullRequest")[1].target.head, pull.head)
	pull.state = "FollowUp"
	app:host_update(update)
	t.equal(ui.find_button(app, "Merge pull request"), nil)
	ui.click_button(app, "Prepare follow-up")
	t.equal(ui.events(app, "PrepareReview"), {{run = run}})
end)
