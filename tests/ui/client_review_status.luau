-- Ported Review & ship screen rendered from the revision-aware ReviewShip view (#356).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.has_text, ui.assert_default_root

local function assert_no_ship_mutations(events)
	for _, ev in ipairs(events) do
		if type(ev) == "table" then
			t.equal(ev.PreparePullRequest, nil, "reading must not emit PreparePullRequest")
			t.equal(ev.CreatePullRequest, nil, "reading must not emit CreatePullRequest")
			t.equal(ev.MergePullRequest, nil, "reading must not emit MergePullRequest")
		end
	end
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_review_status " .. mode .. " drives review, draft, outdated, stale, and ready fixtures",
		function(app)
			app[mode](app)
			local min_x = mode == "desktop" and 244 or nil

			app:open("client-inbox")
			app:open("ship-review")
			require_client_root(app)
			app:assert_text("Ready for review")
			assert(find_button(app, "Write", min_x) ~= nil, "Write button visible")
			app:assert_layout_clean()
			assert_no_ship_mutations(app:take_events())

			app:open("ship-draft")
			require_client_root(app)
			app:assert_text("Draft")
			app:assert_text("Honor retry-after on 429 and 503")
			assert(find_button(app, "Open pull request", min_x) ~= nil, "Open pull request button visible")
			assert(find_button(app, "Write again", min_x) ~= nil, "Write again button visible")
			app:assert_layout_clean()
			assert_no_ship_mutations(app:take_events())

			-- Multi-repo switch stays read-only and updates visible commits.
			local plugins_btn = find_button(app, "heiko-plugins · Draft", min_x)
			assert(plugins_btn ~= nil, "expected multi-repo selector button for heiko-plugins")
			app:click(plugins_btn.id)
			app:assert_layout_clean()
			assert_no_ship_mutations(app:take_events())

			app:open("ship-outdated")
			require_client_root(app)
			app:assert_text("Draft out of date")
			assert(find_button(app, "Write again", min_x) ~= nil, "Write again button visible on outdated draft")
			app:assert_layout_clean()
			assert_no_ship_mutations(app:take_events())

			-- Stale green checks after repush must NOT show Ready to merge or ship-merge.
			app:open("ship-stale")
			require_client_root(app)
			app:assert_text("In review")
			t.equal(has_text(app, "Ready to merge", min_x), false, "stale checks must not show Ready to merge")
			app:assert_layout_clean()
			assert_no_ship_mutations(app:take_events())

			-- Ready to merge exposes safe external link and client Merge control.
			app:open("ship-ready")
			require_client_root(app)
			app:assert_text("Ready to merge")
			assert(find_button(app, "Merge", min_x) ~= nil, "Merge button visible")
			app:assert_layout_clean()
			assert_no_ship_mutations(app:take_events())

			app:take_open_urls()
			click_button(app, "Open on GitHub", min_x)
			local plugin_urls = app:take_open_urls()
			t.equal(#plugin_urls, 1, "Open on GitHub queues one safe external URL for selected sibling repo")
			t.equal(
				plugin_urls[1],
				"https://github.com/cfcosta/heiko-plugins/pull/38",
				"exact safe sibling PR URL queued"
			)

			-- Switch back to heiko-agent and verify its safe external link too.
			local agent_btn = find_button(app, "heiko-agent · Open #142", min_x)
			assert(agent_btn ~= nil, "expected multi-repo selector button for heiko-agent")
			app:click(agent_btn.id)
			app:assert_layout_clean()
			assert_no_ship_mutations(app:take_events())

			click_button(app, "Open on GitHub", min_x)
			local urls = app:take_open_urls()
			t.equal(#urls, 1, "Open on GitHub queues one safe external URL for primary repo")
			t.equal(urls[1], "https://github.com/cfcosta/heiko-agent/pull/142", "exact safe PR URL queued")

			click_button(app, "Back to run", min_x)
			t.equal(app:route(), 'Run(RunId("retry-after"))', "Back to run navigates to run route")
			assert_no_ship_mutations(app:take_events())
		end
	)
end

t.screen("client_review_status drives working, failed, merged, overlong branch, and adapter mutations", function(app)
	app:desktop()
	app:open("client-inbox")
	app:open("ship-draft")
	require_client_root(app)
	app:take_events()

	-- Overlong branch name renders cleanly without overflow.
	local long_branch = "heiko/" .. string.rep("overlong-branch-segment-", 10)
	app:host_update({
		RunHeads = {
			run = "retry-after",
			heads = {
				["heiko-agent"] = "3f2a91c0aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
			},
		},
	})
	app:host_update({
		PullRequest = {
			run = "retry-after",
			pr = {
				repo = "cfcosta/heiko-agent",
				repo_name = "heiko-agent",
				head = long_branch,
				base = "main",
				mergeable = true,
				summary = "3 files over 6 turns",
				tests = "14 tests passed",
				title = "Honor retry-after on 429 and 503",
				body = "Respect retry-after headers.",
				commits = {
					{ title = "feat(heiko-ai): honor retry-after", added = 42, removed = 8 },
				},
				draft = false,
				keep_pushing = true,
				state = "Draft",
				revisions = {
					revision = "3f2a91c0aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
					tests_on = "3f2a91c0aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
				},
			},
		},
	})
	app:assert_layout_clean()
	assert_no_ship_mutations(app:take_events())

	-- Adapter mutation control emits CreatePullRequest on explicit click.
	click_button(app, "Open pull request", 244)
	local open_events = app:take_events()
	local created = nil
	for _, ev in ipairs(open_events) do
		if type(ev) == "table" and ev.CreatePullRequest ~= nil then
			created = ev.CreatePullRequest
		end
	end
	t.equal(created ~= nil, true, "ship-open emits CreatePullRequest")
	t.equal(created.run, "retry-after", "CreatePullRequest targets retry-after")

	-- Failed stage shows error banner and Write again control.
	app:host_update({
		ShipFailed = {
			run = "retry-after",
			error = "GitHub token expired",
		},
	})
	app:host_update({
		PullRequestState = {
			run = "retry-after",
			state = { Failed = "GitHub token expired" },
		},
	})
	app:assert_text("Failed")
	app:assert_text("GitHub token expired")
	assert(find_button(app, "Write again", 244) ~= nil, "Write again button visible on Failed")
	app:assert_layout_clean()

	-- Merged stage clears mutation controls.
	app:host_update({
		PullRequestMerged = {
			run = "retry-after",
			prs = 1,
		},
	})
	app:host_update({
		PullRequestState = {
			run = "retry-after",
			state = {
				Merged = {
					number = 142,
					url = "https://github.com/cfcosta/heiko-agent/pull/142",
				},
			},
		},
	})
	app:assert_text("Merged")
	app:assert_layout_clean()
	assert_no_ship_mutations(app:take_events())
end)

t.screen("client_review_status rejects stale green checks on shortened-revision prefix collision", function(app)
	app:desktop()
	app:open("client-inbox")
	app:open("ship-ready")
	require_client_root(app)
	app:take_events()

	-- Advance head and pushed to a different full SHA that shares the same 8-char prefix `3f2a91c0`.
	app:host_update({
		RunHeads = {
			run = "retry-after",
			heads = {
				["heiko-agent"] = "3f2a91c0bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
			},
		},
	})
	app:host_update({
		PullRequest = {
			run = "retry-after",
			pr = {
				repo = "cfcosta/heiko-agent",
				repo_name = "heiko-agent",
				head = "heiko/retry-after-3f2a91",
				base = "main",
				mergeable = true,
				summary = "3 files over 6 turns",
				tests = "14 tests passed",
				title = "Honor retry-after on 429 and 503",
				body = "Respect retry-after headers.",
				commits = {
					{ title = "feat(heiko-ai): honor retry-after", added = 42, removed = 8 },
				},
				draft = false,
				keep_pushing = true,
				state = {
					Opened = {
						number = 142,
						url = "https://github.com/cfcosta/heiko-agent/pull/142",
						checks = "Passed",
						review = "approved",
						mergeable = true,
					},
				},
				revisions = {
					revision = "3f2a91c0bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
					pushed = "3f2a91c0bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
					tests_on = "3f2a91c0aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
					checks_on = "3f2a91c0aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
				},
			},
		},
	})

	app:assert_text("In review")
	t.equal(has_text(app, "Ready to merge", 244), false, "collision on 8-char prefix must not show Ready to merge")
	app:assert_text("stale, now 3f2a91c0")
	app:assert_layout_clean()
	assert_no_ship_mutations(app:take_events())
end)

t.screen("client_review_status preserves legacy native root opt-in boundary", function(app)
	app:desktop()
	app:open("ship-draft")
	t.equal(app:root().kind, "native", "legacy ship-draft stays on native root without opt-in")
end)
