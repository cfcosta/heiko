-- Ported VCS landed changes independent of interactive tool-call cards (#378).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local click_button, has_text, require_client_root =
	ui.click_button, ui.has_text, ui.assert_default_root

local empty = json.decode("[]")

local function landed_state()
	return {
		landed = {
			{
				repo_id = "api",
				repo_name = "API",
				landing_id = "land-api-1",
				landing_revision = "rev-api-111",
				state = "ready",
				change_count = 2,
				file_count = 1,
				changes = {
					{
						change_id = "kmpqrstuvwxyz111",
						first_line = "API retry budget",
						is_tip = true,
						bookmarks = { "main" },
					},
					{
						change_id = "kmpqrstuvwxyz110",
						first_line = "API base types",
						is_tip = false,
					},
				},
				files = {
					{
						path = "src/lib.rs",
						kind = "modified",
						added = 4,
						removed = 1,
					},
				},
			},
			{
				repo_id = "web",
				repo_name = "Web",
				landing_id = "land-web-1",
				landing_revision = "rev-web-222",
				state = "ready",
				change_count = 1,
				file_count = 1,
				changes = {
					{
						change_id = "zxywvutsrqpon222",
						first_line = "Web header layout",
						is_tip = true,
					},
				},
				files = {
					{
						path = "src/lib.rs",
						kind = "added",
						added = 7,
						removed = 0,
					},
				},
			},
			{
				repo_id = "docs",
				repo_name = "Docs",
				landing_id = "land-empty",
				landing_revision = "rev-docs-000",
				state = "empty",
				change_count = 0,
				file_count = 0,
			},
			{
				repo_id = "ops",
				repo_name = "Ops",
				landing_id = "land-unavail",
				landing_revision = "rev-ops-999",
				state = "unavailable",
				unavailable_reason = "Landing snapshot was garbage-collected.",
				change_count = 0,
				file_count = 0,
			},
		},
	}
end

local function make_run_with_landings(run_id)
	return {
		Run = {
			id = run_id,
			project = "proj-vcs",
			title = "Landed changes test",
			agent = "coder",
			model = "gpt-6-luna",
			status = { Finished = "Stop" },
			turn = 1,
			items = {
				{
					Tool = {
						call_id = "call-1",
						tool = "vcs_diff",
						summary = "src/lib.rs",
						state = { Done = { summary = "1 file" } },
						data = {
							args = { path = "src/lib.rs" },
							updates = empty,
						},
						size = 16,
						anchors = empty,
					},
				},
			},
			plan = empty,
			limits = { elapsed = { secs = 0, nanos = 0 } },
			usage = { tokens = 0, cost = 0, plugin_cost = 0 },
			context = { used = 0 },
			plugins = empty,
			plugin_states = {
				["heiko-vcs"] = landed_state(),
			},
			children = empty,
			origin = "Root",
			started = "just now",
			log = empty,
			cost_before = 0,
			heads = {},
		},
	}
end

local function fetch_key(repo_id, landing_id, landing_revision, path)
	return string.format("landed-diff:%s:%s:%s:%s", repo_id, landing_id, landing_revision, path)
end

local function open_run(app, mode, run_id)
	app[mode](app)
	app:seed_catalog({
		projects = {
			{ id = "proj-vcs", name = "VCS" },
		},
	})
	app:host_update({ History = empty })
	app:open("client-inbox")
	require_client_root(app)
	app:host_update(make_run_with_landings(run_id))
	if mode == "phone" then
		click_button(app, "Runs")
	end
	click_button(app, "Landed changes test")
	app:assert_route('Run(RunId("' .. run_id .. '"))')
	app:take_events()
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_vcs_landed " .. mode .. " inspects two repos touching the same path with native diffs",
		function(app)
			open_run(app, mode, "run-landed-" .. mode)
			local min_x = mode == "desktop" and 244 or nil
			app:assert_layout_clean()
			ui.quiet(app)

			t.equal(has_text(app, "API · rev rev-api-111 · 2 changes · 1 file", min_x), true)

			click_button(app, "Landed file api/src/lib.rs", min_x)
			local api_events = app:take_events()
			t.equal(#api_events, 1, "expanding api/src/lib.rs emits one read-only PluginFetch")
			assert(api_events[1].PluginFetch ~= nil, "expected PluginFetch")
			t.equal(api_events[1].PluginFetch.plugin, "heiko-vcs")
			t.equal(
				api_events[1].PluginFetch.key,
				fetch_key("api", "land-api-1", "rev-api-111", "src/lib.rs")
			)

			app:host_update({
				PluginFetched = {
					plugin = "heiko-vcs",
					key = fetch_key("api", "land-api-1", "rev-api-111", "src/lib.rs"),
					reply = {
						piece = "diff",
						path = "src/lib.rs",
						text = "@@ -1,1 +1,2 @@\n-old api\n+new api landed line\n",
					},
				},
			})
			app:assert_text("new api landed line")
			app:assert_layout_clean()

			click_button(app, "Landing web land-web-1", min_x)
			ui.quiet(app)
			t.equal(has_text(app, "Web · rev rev-web-222 · 1 change · 1 file", min_x), true)
			ui.assert_not_text(app, "new api landed line", "api hunks must not leak to web landing")

			click_button(app, "Landed file web/src/lib.rs", min_x)
			local web_events = app:take_events()
			t.equal(#web_events, 1, "expanding web/src/lib.rs emits one read-only PluginFetch")
			app:host_update({
				PluginFetched = {
					plugin = "heiko-vcs",
					key = fetch_key("web", "land-web-1", "rev-web-222", "src/lib.rs"),
					reply = {
						piece = "diff",
						path = "src/lib.rs",
						text = "@@ -0,0 +1,1 @@\n+new web landed line\n",
					},
				},
			})
			app:assert_text("new web landed line")
			ui.assert_not_text(app, "new api landed line")
			app:assert_layout_clean()
		end
	)
end

t.screen(
	"client_vcs_landed drops late prior-landing response and distinguishes unavailable from verified empty",
	function(app)
		open_run(app, "desktop", "run-landed-late")
		local min_x = 244

		-- Expand api/src/lib.rs, then immediately switch to web before api replies.
		click_button(app, "Landed file api/src/lib.rs", min_x)
		local events = app:take_events()
		t.equal(#events, 1)

		click_button(app, "Landing web land-web-1", min_x)
		ui.quiet(app)

		-- Deliver late response for api while web is selected: must be dropped.
		app:host_update({
			PluginFetched = {
				plugin = "heiko-vcs",
				key = fetch_key("api", "land-api-1", "rev-api-111", "src/lib.rs"),
				reply = {
					piece = "diff",
					path = "src/lib.rs",
					text = "@@ -1,1 +1,1 @@\n+late stale api hunk\n",
				},
			},
		})
		ui.assert_not_text(app, "late stale api hunk", "late response from prior landing must be dropped")
		ui.quiet(app)

		-- Verified empty landing vs unavailable landing have visibly distinct copy.
		click_button(app, "Landing docs land-empty", min_x)
		ui.quiet(app)
		t.equal(has_text(app, "Verified empty landing (0 changes).", min_x), true)
		ui.assert_not_text(app, "Landing snapshot was garbage-collected.")

		click_button(app, "Landing ops land-unavail", min_x)
		ui.quiet(app)
		t.equal(has_text(app, "Landing snapshot was garbage-collected.", min_x), true)
		ui.assert_not_text(app, "Verified empty landing (0 changes).")
		app:assert_layout_clean()
	end
)
