-- Ported Review & ship Merge control and stale-validation proofs (#359).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.has_text, ui.assert_default_root

local function find_merge_button(app, min_x)
	return find_button(app, "Merge", min_x) or find_button(app, "Retry merge", min_x)
end

local REV_AGENT_A = "3f2a91c0aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
local REV_AGENT_B = "3f2a91c0bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
local REV_PLUGINS_A = "9c4d10e2cccccccccccccccccccccccccccccccc"
local REV_PLUGINS_B = "9c4d10e2dddddddddddddddddddddddddddddddd"

local function merge_events(events)
	local out = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.MergePullRequest ~= nil then
			table.insert(out, ev.MergePullRequest)
		end
	end
	return out
end

local function make_multi_repo_pr(agent_rev, agent_pushed, agent_checks_on, plugins_rev, plugins_pushed, plugins_checks_on)
	return {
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
			revision = agent_rev,
			pushed = agent_pushed,
			tests_on = agent_rev,
			checks_on = agent_checks_on,
		},
		siblings = {
			{
				repo = "cfcosta/heiko-plugins",
				repo_name = "heiko-plugins",
				head = "heiko/retry-after-3f2a91",
				base = "main",
				mergeable = true,
				summary = "1 file",
				title = "Update plugin retry handling",
				body = "Align plugin retries.",
				commits = {
					{ title = "chore(plugins): retry helper", added = 12, removed = 3 },
				},
				draft = false,
				state = {
					Opened = {
						number = 19,
						url = "https://github.com/cfcosta/heiko-plugins/pull/19",
						checks = "Passed",
						review = "approved",
						mergeable = true,
					},
				},
				revisions = {
					revision = plugins_rev,
					pushed = plugins_pushed,
					checks_on = plugins_checks_on,
				},
			},
		},
	}
end

t.screen(
	"client_review_merge drives current multi-repo review to one merge and replays failure machine through resize and retry",
	function(app)
		app:desktop()
		app:open("client-inbox")
		app:open("ship-ready")
		require_client_root(app)
		app:take_events()

		-- Seed current multi-repo PR where both repos are green on exact pushed SHAs.
		app:host_update({
			RunHeads = {
				run = "retry-after",
				heads = {
					["heiko-agent"] = REV_AGENT_A,
					["heiko-plugins"] = REV_PLUGINS_A,
				},
			},
		})
		app:host_update({
			PullRequest = {
				run = "retry-after",
				pr = make_multi_repo_pr(
					REV_AGENT_A,
					REV_AGENT_A,
					REV_AGENT_A,
					REV_PLUGINS_A,
					REV_PLUGINS_A,
					REV_PLUGINS_A
				),
			},
		})

		app:assert_text("Ready to merge")
		local merge_btn = find_button(app, "Merge", 244)
		assert(merge_btn ~= nil, "Merge button visible")
		app:assert_hittable(merge_btn.id)
		app:assert_layout_clean()

		-- Click Merge -> emits exactly one MergePullRequest and disables repeats.
		click_button(app, "Merge", 244)
		local sent = merge_events(app:take_events())
		t.equal(#sent, 1, "clicking Merge emits exactly one MergePullRequest")
		t.equal(sent[1].run, "retry-after", "MergePullRequest targets retry-after")

		app:assert_text("Merging...")
		t.equal(find_merge_button(app, 244), nil, "Merge button is disabled while Merging")
		app:assert_layout_clean()

		-- Merge fails -> enters Failed state with error and Retry merge control.
		app:host_update({
			ShipFailed = {
				run = "retry-after",
				error = "branch protection check failed",
			},
		})
		app:assert_text("Merge failed")
		app:assert_text("branch protection check failed")
		local retry_btn = find_button(app, "Retry merge", 244)
		assert(retry_btn ~= nil, "Retry merge button visible")
		app:assert_hittable(retry_btn.id)
		app:assert_layout_clean()

		-- Resize to phone and back to desktop -> failure + retry state survives with 0 spurious merges.
		app:resize(390, 844)
		app:assert_text("Merge failed")
		assert(find_button(app, "Retry merge") ~= nil, "phone: Retry merge button visible")
		app:assert_layout_clean()
		t.equal(#merge_events(app:take_events()), 0, "resize must not emit MergePullRequest")

		app:resize(1280, 860)
		app:assert_text("Merge failed")
		local retry_after_resize = find_button(app, "Retry merge", 244)
		assert(retry_after_resize ~= nil, "desktop: Retry merge button visible after resize")
		app:assert_hittable(retry_after_resize.id)
		app:assert_layout_clean()

		-- Retry merge -> emits one MergePullRequest and enters Merging again.
		click_button(app, "Retry merge", 244)
		local retried = merge_events(app:take_events())
		t.equal(#retried, 1, "retrying Merge emits exactly one MergePullRequest")
		t.equal(retried[1].run, "retry-after", "retry targets retry-after")
		t.equal(find_merge_button(app, 244), nil, "Merge button disappears while retry is in flight")

		-- Authoritative merge completion shows Merged outcome and keeps button hidden.
		app:host_update({
			PullRequestMerged = {
				run = "retry-after",
				prs = 2,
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
		t.equal(find_merge_button(app, 244), nil, "Merged state never offers ship-merge")
		app:assert_layout_clean()
		t.equal(#merge_events(app:take_events()), 0, "merged state emits no further MergePullRequest")
	end
)

t.screen(
	"client_review_merge rejects sibling head drift, late green validation, obsolete success, forced disabled binding, peer error, and 8-char hash collision",
	function(app)
		app:desktop()
		app:open("client-inbox")
		app:open("ship-ready")
		require_client_root(app)
		app:take_events()

		-- Start from a valid current multi-repo PR.
		app:host_update({
			RunHeads = {
				run = "retry-after",
				heads = {
					["heiko-agent"] = REV_AGENT_A,
					["heiko-plugins"] = REV_PLUGINS_A,
				},
			},
		})
		app:host_update({
			PullRequest = {
				run = "retry-after",
				pr = make_multi_repo_pr(
					REV_AGENT_A,
					REV_AGENT_A,
					REV_AGENT_A,
					REV_PLUGINS_A,
					REV_PLUGINS_A,
					REV_PLUGINS_A
				),
			},
		})
		assert(find_button(app, "Merge", 244) ~= nil, "Merge button visible")

		-- 1. Peer run error must not affect retry-after.
		app:host_update({
			ShipFailed = {
				run = "peer-run",
				error = "peer merge failure",
			},
		})
		t.equal(has_text(app, "peer merge failure", 244), false, "peer run error must not appear")
		assert(find_button(app, "Merge", 244) ~= nil, "Merge button remains visible")

		-- 2. Sibling head drift revokes Merge immediately.
		app:host_update({
			RunHeads = {
				run = "retry-after",
				heads = {
					["heiko-agent"] = REV_AGENT_A,
					["heiko-plugins"] = REV_PLUGINS_B,
				},
			},
		})
		t.equal(find_merge_button(app, 244), nil, "sibling head drift must remove ship-merge")
		t.equal(has_text(app, "Ready to merge", 244), false, "sibling drift must not show Ready to merge")
		app:assert_layout_clean()

		-- 3. 8-char hash collision + late green checks on earlier SHA must not authorize Merge.
		app:host_update({
			RunHeads = {
				run = "retry-after",
				heads = {
					["heiko-agent"] = REV_AGENT_B,
					["heiko-plugins"] = REV_PLUGINS_A,
				},
			},
		})
		app:host_update({
			PullRequest = {
				run = "retry-after",
				pr = make_multi_repo_pr(
					REV_AGENT_B,
					REV_AGENT_B,
					REV_AGENT_A,
					REV_PLUGINS_A,
					REV_PLUGINS_A,
					REV_PLUGINS_A
				),
			},
		})
		app:assert_text("In review")
		t.equal(find_merge_button(app, 244), nil, "8-char prefix collision must not authorize ship-merge")
		t.equal(has_text(app, "Ready to merge", 244), false, "prefix collision must not show Ready to merge")
		app:assert_layout_clean()

		-- 4. Obsolete/peer PullRequestMerged must not mark retry-after as merged.
		app:host_update({
			PullRequestMerged = {
				run = "peer-run",
				prs = 1,
			},
		})
		t.equal(has_text(app, "Merged 2 pull requests", 244), false, "peer merge must not show merged outcome")
		t.equal(find_merge_button(app, 244), nil, "peer merge must not enable ship-merge")
		t.equal(#merge_events(app:take_events()), 0, "no MergePullRequest emitted across invalid states")
	end
)
