-- Ported pull request writing and per-repository draft editing (#357).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, require_client_root =
	ui.find_button, ui.click_button, ui.assert_default_root

local REPO_AGENT = "cfcosta/heiko-agent"
local REPO_PLUGINS = "cfcosta/heiko-plugins"
local REV_AGENT = "3f2a91c0aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
local REV_PLUGINS = "9c4d10e2cccccccccccccccccccccccccccccccc"

local function count_events(events, key)
	local n = 0
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev[key] ~= nil then
			n = n + 1
		end
	end
	return n
end

local function find_create_pr(events)
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.CreatePullRequest ~= nil then
			return ev.CreatePullRequest
		end
	end
	return nil
end

local function make_multi_repo_pr(primary_first, agent_title, agent_body, plugins_title, plugins_body)
	local agent = {
		repo = REPO_AGENT,
		repo_name = "heiko-agent",
		head = "heiko/retry-after-3f2a91",
		base = "main",
		mergeable = true,
		summary = "3 files over 6 turns",
		tests = "14 tests passed",
		title = agent_title,
		body = agent_body,
		commits = {
			{ title = "feat(heiko-ai): honor retry-after", added = 42, removed = 8 },
		},
		draft = false,
		keep_pushing = true,
		state = "Draft",
		revisions = {
			revision = REV_AGENT,
			pushed = REV_AGENT,
			tests_on = REV_AGENT,
		},
	}
	local plugins = {
		repo = REPO_PLUGINS,
		repo_name = "heiko-plugins",
		head = "heiko/retry-after-3f2a91",
		base = "main",
		mergeable = true,
		summary = "1 file",
		title = plugins_title,
		body = plugins_body,
		commits = {
			{ title = "chore(plugins): retry helper", added = 12, removed = 3 },
		},
		draft = false,
		keep_pushing = true,
		state = "Draft",
		revisions = {
			revision = REV_PLUGINS,
			pushed = REV_PLUGINS,
		},
	}
	if primary_first then
		agent.siblings = { plugins }
		return agent
	else
		plugins.siblings = { agent }
		return plugins
	end
end

t.screen(
	"client_review_draft: multi-repo prepare, edit two titles and bodies, resize, reopen, retry refusal",
	function(app)
		app:desktop()
		app:open("client-inbox")
		app:open("ship-review")
		require_client_root(app)
		app:take_events()

		-- 1. Click Write once -> exactly 1 PreparePullRequest, 0 CreatePullRequest.
		click_button(app, "Write", 244)
		local write_events = app:take_events()
		t.equal(count_events(write_events, "PreparePullRequest"), 1, "Write emits exactly one PreparePullRequest")
		t.equal(count_events(write_events, "CreatePullRequest"), 0, "Write never emits CreatePullRequest")
		app:assert_text("Writing pull request...")
		app:assert_layout_clean()

		-- Redraw/resize while writing never emits a second PreparePullRequest.
		app:resize(900, 720)
		app:resize(1280, 860)
		t.equal(count_events(app:take_events(), "PreparePullRequest"), 0, "redraw does not re-emit PreparePullRequest")

		-- 2. Simulate prepare refusal -> error visible, retry via Write again.
		app:host_update({
			ShipFailed = {
				run = "retry-after",
				error = "Draft generator refused: rate limit",
			},
		})
		app:assert_text("Draft generator refused: rate limit")
		assert(find_button(app, "Write again", 244) ~= nil, "expected Write again retry button after refusal")
		click_button(app, "Write again", 244)
		local retry_events = app:take_events()
		t.equal(count_events(retry_events, "PreparePullRequest"), 1, "retry emits exactly one PreparePullRequest")
		t.equal(count_events(retry_events, "CreatePullRequest"), 0, "retry never emits CreatePullRequest")

		-- 3. Deliver multi-repo draft.
		app:host_update({
			RunHeads = {
				run = "retry-after",
				heads = {
					["heiko-agent"] = REV_AGENT,
					["heiko-plugins"] = REV_PLUGINS,
				},
			},
		})
		app:host_update({
			PullRequest = {
				run = "retry-after",
				pr = make_multi_repo_pr(
					true,
					"Honor retry-after",
					"Respect 429 headers.",
					"Update plugin retries",
					"Align plugin backoff."
				),
			},
		})
		app:assert_visible("pr-title-" .. REPO_AGENT)
		app:assert_visible("pr-body-" .. REPO_AGENT)
		app:assert_visible("pr-title-" .. REPO_PLUGINS)
		app:assert_visible("pr-body-" .. REPO_PLUGINS)
		app:assert_layout_clean()
		app:take_events()

		-- 4. Edit both repositories' titles and bodies.
		app:click("pr-title-" .. REPO_AGENT)
		app:type(" v2")
		app:click("pr-body-" .. REPO_AGENT)
		app:type(" Cap at 60s.")
		app:click("pr-title-" .. REPO_PLUGINS)
		app:type(" v2")
		app:click("pr-body-" .. REPO_PLUGINS)
		app:type(" Add jitter.")

		-- 5. Resize (phone -> desktop) and reopen Review & ship via Run route.
		app:resize(390, 844)
		app:assert_layout_clean()
		app:resize(1280, 860)
		app:assert_layout_clean()

		click_button(app, "Back to run", 244)
		t.equal(app:route(), 'Run(RunId("retry-after"))', "navigated back to run")
		click_button(app, "Review & ship", 244)
		t.equal(app:route(), 'PullRequest(RunId("retry-after"))', "reopened Review & ship")
		app:assert_layout_clean()
		t.equal(count_events(app:take_events(), "CreatePullRequest"), 0, "reopen does not emit CreatePullRequest")

		-- 6. Existing Open handler receives exact edited titles and bodies (including sibling_edits).
		click_button(app, "Open pull request", 244)
		local open_events = app:take_events()
		t.equal(count_events(open_events, "CreatePullRequest"), 1, "ship-open emits CreatePullRequest")
		local created = find_create_pr(open_events)
		assert(created ~= nil, "expected CreatePullRequest payload")
		t.equal(created.run, "retry-after", "CreatePullRequest targets retry-after")
		t.equal(created.title, "Honor retry-after v2", "primary title matches edit")
		t.equal(created.body, "Respect 429 headers. Cap at 60s.", "primary body matches edit")
		t.equal(#created.sibling_edits, 1, "one sibling edit forwarded")
		t.equal(created.sibling_edits[1].repo, REPO_PLUGINS, "sibling edit targets heiko-plugins")
		t.equal(created.sibling_edits[1].title, "Update plugin retries v2", "sibling title matches edit")
		t.equal(created.sibling_edits[1].body, "Align plugin backoff. Add jitter.", "sibling body matches edit")
	end
)

t.screen(
	"client_review_draft: reorder repos and deliver obsolete prepare response after editing",
	function(app)
		app:desktop()
		app:open("client-inbox")
		app:open("ship-draft")
		require_client_root(app)

		app:host_update({
			RunHeads = {
				run = "retry-after",
				heads = {
					["heiko-agent"] = REV_AGENT,
					["heiko-plugins"] = REV_PLUGINS,
				},
			},
		})
		app:host_update({
			PullRequest = {
				run = "retry-after",
				pr = make_multi_repo_pr(
					true,
					"Agent initial",
					"Agent body.",
					"Plugins initial",
					"Plugins body."
				),
			},
		})
		app:take_events()

		-- Edit both repos' titles and bodies.
		app:click("pr-title-" .. REPO_AGENT)
		app:type(" [edited]")
		app:click("pr-body-" .. REPO_AGENT)
		app:type(" Keep agent.")
		app:click("pr-title-" .. REPO_PLUGINS)
		app:type(" [edited]")
		app:click("pr-body-" .. REPO_PLUGINS)
		app:type(" Keep plugins.")

		-- Reorder repos (heiko-plugins first) and deliver obsolete prepare draft text.
		app:host_update({
			PullRequest = {
				run = "retry-after",
				pr = make_multi_repo_pr(
					false,
					"Obsolete agent draft",
					"Stale agent body",
					"Obsolete plugins draft",
					"Stale plugins body"
				),
			},
		})

		-- Redraw/resize must not emit PreparePullRequest or implicit CreatePullRequest.
		app:resize(760, 640)
		app:resize(1280, 860)
		app:assert_layout_clean()
		local idle_events = app:take_events()
		t.equal(count_events(idle_events, "PreparePullRequest"), 0, "redraw never emits PreparePullRequest")
		t.equal(count_events(idle_events, "CreatePullRequest"), 0, "no implicit CreatePullRequest")

		-- Explicit Open verifies no swapped fields and no cleared newer edits.
		click_button(app, "Open pull request", 244)
		local open_events = app:take_events()
		t.equal(count_events(open_events, "CreatePullRequest"), 1, "explicit Open emits one CreatePullRequest")
		local created = find_create_pr(open_events)
		assert(created ~= nil, "expected CreatePullRequest payload")
		t.equal(created.title, "Plugins initial [edited]", "plugins title preserved after reorder")
		t.equal(created.body, "Plugins body. Keep plugins.", "plugins body preserved after reorder")
		t.equal(#created.sibling_edits, 1, "agent edit preserved in sibling_edits")
		t.equal(created.sibling_edits[1].repo, REPO_AGENT, "sibling edit targets heiko-agent")
		t.equal(created.sibling_edits[1].title, "Agent initial [edited]", "agent title not swapped or cleared")
		t.equal(created.sibling_edits[1].body, "Agent body. Keep agent.", "agent body not swapped or cleared")
	end
)
