-- Ported Review & ship Open pull request control and stale-proposal proofs (#358).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.has_text, ui.assert_default_root

local REPO_AGENT = "cfcosta/heiko-agent"
local REPO_PLUGINS = "cfcosta/heiko-plugins"
local REV_AGENT_A = "3f2a91c0aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
local REV_PLUGINS_A = "9c4d10e2cccccccccccccccccccccccccccccccc"
local REV_PLUGINS_B = "9c4d10e2dddddddddddddddddddddddddddddddd"
local empty = json.decode("[]")

local function find_open_button(app, min_x)
	return find_button(app, "Open pull request", min_x) or find_button(app, "Retry open", min_x)
end

local function create_events(events)
	local out = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.CreatePullRequest ~= nil then
			table.insert(out, ev.CreatePullRequest)
		end
	end
	return out
end

local function make_multi_repo_draft(with_sibling, state_agent, state_plugins)
	local siblings = {}
	if with_sibling then
		table.insert(siblings, {
			repo = REPO_PLUGINS,
			repo_name = "heiko-plugins",
			head = "heiko/retry-after-3f2a91",
			base = "main",
			mergeable = true,
			summary = "1 file",
			title = "Update plugin retries",
			body = "Align plugin backoff.",
			commits = {
				{ title = "chore(plugins): retry helper", added = 12, removed = 3 },
			},
			draft = false,
			state = state_plugins or "Draft",
			revisions = {
				revision = REV_PLUGINS_A,
				pushed = REV_PLUGINS_A,
			},
		})
	else
		siblings = empty
	end
	return {
		repo = REPO_AGENT,
		repo_name = "heiko-agent",
		head = "heiko/retry-after-3f2a91",
		base = "main",
		mergeable = true,
		summary = "3 files over 6 turns",
		tests = "14 tests passed",
		title = "Honor retry-after",
		body = "Respect 429 headers.",
		commits = {
			{ title = "feat(heiko-ai): honor retry-after", added = 42, removed = 8 },
		},
		draft = false,
		keep_pushing = true,
		state = state_agent or "Draft",
		revisions = {
			revision = REV_AGENT_A,
			pushed = REV_AGENT_A,
			tests_on = REV_AGENT_A,
		},
		siblings = siblings,
	}
end

local function make_opened_multi_repo_pr()
	return make_multi_repo_draft(
		true,
		{
			Opened = {
				number = 142,
				url = "https://github.com/cfcosta/heiko-agent/pull/142",
				checks = "Running",
				review = "pending",
				mergeable = true,
			},
		},
		{
			Opened = {
				number = 19,
				url = "https://github.com/cfcosta/heiko-plugins/pull/19",
				checks = "Running",
				review = "pending",
				mergeable = true,
			},
		}
	)
end

local function make_run(id, status)
	return {
		id = id,
		title = "Honor retry-after",
		agent = "coder",
		model = "gpt-6-luna",
		status = status,
		turn = 1,
		items = empty,
		plan = empty,
		limits = { elapsed = { secs = 0, nanos = 0 } },
		usage = { tokens = 0, cost = 0, plugin_cost = 0 },
		context = { used = 0 },
		plugins = empty,
		children = empty,
		origin = "Root",
		started = "just now",
		log = empty,
		cost_before = 0,
		heads = {
			["heiko-agent"] = REV_AGENT_A,
			["heiko-plugins"] = REV_PLUGINS_A,
		},
	}
end

t.screen(
	"client_review_open_edits_two_repos_opens_retries_and_disables_pending",
	function(app)
		app:desktop()
		app:open("client-inbox")
		app:open("ship-draft")
		require_client_root(app)
		app:take_events()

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
				pr = make_multi_repo_draft(true),
			},
		})

		-- Edit both repositories' titles and bodies before opening.
		app:click("pr-title-" .. REPO_AGENT)
		app:type(" v2")
		app:click("pr-body-" .. REPO_AGENT)
		app:type(" Cap at 60s.")
		app:click("pr-title-" .. REPO_PLUGINS)
		app:type(" v2")
		app:click("pr-body-" .. REPO_PLUGINS)
		app:type(" Add jitter.")

		local open_btn = find_button(app, "Open pull request", 244)
		assert(open_btn ~= nil, "Open pull request button visible")
		app:assert_hittable(open_btn.id)
		app:assert_layout_clean()

		-- Accept Open -> emits exactly one CreatePullRequest with exact sibling_edits.
		click_button(app, "Open pull request", 244)
		local sent = create_events(app:take_events())
		t.equal(#sent, 1, "clicking Open pull request emits exactly one CreatePullRequest")
		t.equal(sent[1].run, "retry-after", "CreatePullRequest targets retry-after")
		t.equal(sent[1].title, "Honor retry-after v2", "primary title matches edit")
		t.equal(sent[1].body, "Respect 429 headers. Cap at 60s.", "primary body matches edit")
		t.equal(#sent[1].sibling_edits, 1, "sibling_edits carries plugins edit")
		t.equal(sent[1].sibling_edits[1].repo, REPO_PLUGINS, "sibling edit targets heiko-plugins")
		t.equal(sent[1].sibling_edits[1].title, "Update plugin retries v2", "sibling title matches edit")
		t.equal(sent[1].sibling_edits[1].body, "Align plugin backoff. Add jitter.", "sibling body matches edit")

		-- Pending disables repeat activation at desktop and phone widths.
		app:assert_text("Opening pull request...")
		t.equal(find_open_button(app, 244), nil, "desktop: Open button disabled while Opening")
		app:assert_layout_clean()

		app:resize(390, 844)
		app:assert_text("Opening pull request...")
		t.equal(find_open_button(app), nil, "phone: Open button disabled while Opening")
		app:assert_layout_clean()
		t.equal(#create_events(app:take_events()), 0, "resize while Opening must not emit CreatePullRequest")

		app:resize(1280, 860)
		app:assert_layout_clean()

		-- Rejection from fake forge -> Failed with Retry open control surviving resize.
		app:host_update({
			ShipFailed = {
				run = "retry-after",
				error = "forge rejected create: branch protected",
			},
		})
		app:assert_text("Open failed")
		app:assert_text("forge rejected create: branch protected")
		local retry_btn = find_button(app, "Retry open", 244)
		assert(retry_btn ~= nil, "Retry open button visible")
		app:assert_hittable(retry_btn.id)
		app:assert_layout_clean()

		app:resize(390, 844)
		app:assert_text("Open failed")
		assert(find_button(app, "Retry open") ~= nil, "phone: Retry open button visible")
		app:assert_layout_clean()
		t.equal(#create_events(app:take_events()), 0, "resize on Failed must not emit CreatePullRequest")

		app:resize(1280, 860)
		local retry_after_resize = find_button(app, "Retry open", 244)
		assert(retry_after_resize ~= nil, "desktop: Retry open visible after resize")
		app:assert_hittable(retry_after_resize.id)

		-- Intentional retry emits one CreatePullRequest with exact edited payload.
		click_button(app, "Retry open", 244)
		local retried = create_events(app:take_events())
		t.equal(#retried, 1, "Retry open emits exactly one CreatePullRequest")
		t.equal(retried[1].run, "retry-after", "retry targets retry-after")
		t.equal(retried[1].title, "Honor retry-after v2", "retry preserves primary title")
		t.equal(retried[1].body, "Respect 429 headers. Cap at 60s.", "retry preserves primary body")
		t.equal(#retried[1].sibling_edits, 1, "retry preserves sibling_edits")
		t.equal(find_open_button(app, 244), nil, "Open button hidden while retry is in flight")

		-- Authoritative opened response transitions to Opened and keeps button hidden.
		app:host_update({
			PullRequest = {
				run = "retry-after",
				pr = make_opened_multi_repo_pr(),
			},
		})
		app:assert_text("Opened 2 pull requests")
		t.equal(find_open_button(app, 244), nil, "Opened state never offers ship-open")
		app:assert_layout_clean()
		t.equal(#create_events(app:take_events()), 0, "Opened state emits no further CreatePullRequest")
	end
)

t.screen(
	"client_review_open_rejects_head_drift_removed_repo_expired_grant_and_unrelated_response",
	function(app)
		app:desktop()
		app:open("client-inbox")
		app:open("ship-draft")
		require_client_root(app)
		app:take_events()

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
				pr = make_multi_repo_draft(true),
			},
		})
		assert(find_button(app, "Open pull request", 244) ~= nil, "Open pull request button visible")

		-- 1. Peer run error and peer PR response must not leak into retry-after.
		app:host_update({
			ShipFailed = {
				run = "peer-run",
				error = "peer open failure",
			},
		})
		app:host_update({
			PullRequest = {
				run = "peer-run",
				pr = make_opened_multi_repo_pr(),
			},
		})
		t.equal(has_text(app, "peer open failure", 244), false, "peer error must not appear")
		assert(find_button(app, "Open pull request", 244) ~= nil, "Open pull request remains visible")

		-- 2. Sibling head drift (including 8-char prefix collision) revokes Open immediately.
		app:host_update({
			RunHeads = {
				run = "retry-after",
				heads = {
					["heiko-agent"] = REV_AGENT_A,
					["heiko-plugins"] = REV_PLUGINS_B,
				},
			},
		})
		t.equal(find_open_button(app, 244), nil, "head drift must remove ship-open")
		app:assert_layout_clean()

		-- 3. Restoring head with removed repo, then expiring open grant (run becomes Running) revokes Open.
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
				pr = make_multi_repo_draft(false),
			},
		})
		assert(find_button(app, "Open pull request", 244) ~= nil, "Open visible for updated 1-repo draft")

		app:host_update({
			Run = make_run("retry-after", "Running"),
		})
		t.equal(find_open_button(app, 244), nil, "expired open grant (live run) must remove ship-open")
		app:assert_layout_clean()
		t.equal(#create_events(app:take_events()), 0, "no CreatePullRequest emitted on drift or expired grant")

		-- 4. Unrelated PR response while Opening cannot settle in-flight Open request.
		app:host_update({
			Run = make_run("retry-after", { Finished = "Stop" }),
		})
		click_button(app, "Open pull request", 244)
		t.equal(#create_events(app:take_events()), 1, "Open emits one CreatePullRequest")
		app:assert_text("Opening pull request...")

		app:host_update({
			PullRequest = {
				run = "peer-run",
				pr = make_opened_multi_repo_pr(),
			},
		})
		app:assert_text("Opening pull request...")
		t.equal(has_text(app, "Opened 2 pull requests", 244), false, "peer response must not settle Opening")
		t.equal(find_open_button(app, 244), nil, "Open stays disabled while Opening")
		t.equal(#create_events(app:take_events()), 0, "no extra CreatePullRequest on peer response")
	end
)
