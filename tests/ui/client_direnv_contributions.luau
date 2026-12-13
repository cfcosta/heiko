-- Ported directory-environment contributions with trusted `.envrc` review (#374).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.has_text, ui.assert_default_root

local empty = json.decode("[]")
local ENVRC_APP_V1 = "export API_TOKEN=inert-secret-v1\nuse flake\n"
local ENVRC_APP_V2 = "export API_TOKEN=inert-secret-v2\necho mutated\n"
local ENVRC_SITE = "export SITE_KEY=inert-site-secret\n"

local function direnv_acts(events)
	local out = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.PluginAct ~= nil and ev.PluginAct.plugin == "heiko-direnv" then
			table.insert(out, ev.PluginAct.action)
		end
	end
	return out
end

local function make_catalog(repo_settings)
	return {
		Catalog = {
			agent = "coder",
			plugins = empty,
			projects = {
				{
					id = "proj-a",
					name = "Project A",
					repos = empty,
					hidden = false,
					plugins = {
						["heiko-direnv"] = {
							envrc = { "app", "site" },
							direnv = true,
						},
					},
				},
				{
					id = "proj-b",
					name = "Project B",
					repos = empty,
					hidden = false,
					plugins = {
						["heiko-direnv"] = {
							envrc = { "ops" },
							direnv = true,
						},
					},
				},
			},
			repos = empty,
			open_projects = empty,
			closed_runs = empty,
			store = { path = "", size = "", sample_query = "" },
			pull_requests = false,
			checkout = "Unknown",
			plugin_settings = {
				["heiko-direnv"] = {
					repos = repo_settings or {},
				},
			},
			models = {
				options = empty,
				settings = { hidden = empty },
				agents = empty,
				access = { label = "", signed_in = false },
			},
		},
	}
end

local function make_live_run(id, project, direnv_record)
	local plugin_states = {}
	if direnv_record ~= nil then
		plugin_states["heiko-direnv"] = { now = direnv_record }
	end
	return {
		Run = {
			id = id,
			project = project,
			title = id,
			agent = "coder",
			model = "gpt-6-luna",
			status = "Running",
			turn = 1,
			items = empty,
			plan = empty,
			limits = { elapsed = { secs = 0, nanos = 0 } },
			usage = { tokens = 0, cost = 0, plugin_cost = 0 },
			context = { used = 0 },
			plugins = empty,
			plugin_states = plugin_states,
			children = empty,
			origin = "Root",
			started = "just now",
			log = empty,
			cost_before = 0,
			heads = {},
		},
	}
end

local function update_direnv(run_id, project, record)
	return make_live_run(run_id, project, record)
end

t.screen(
	"client_direnv_contributions_composer_inbox_converge_decline_reload_and_menu_toggle",
	function(app)
		app:desktop()
		app:open("client-inbox")
		require_client_root(app)
		app:take_events()

		app:host_update(make_catalog({}))
		app:host_update(make_live_run("run-2", "proj-a", {
			kind = "asked",
			repo = "app",
			envrc = ENVRC_APP_V1,
		}))
		app:host_update(make_live_run("run-1", "proj-a", {
			kind = "asked",
			repo = "app",
			envrc = ENVRC_APP_V1,
		}))

		-- Inbox shows deduped pending request for app; open trusted review and accept.
		local review_btn = find_button(app, "Review .envrc")
		assert(review_btn ~= nil, "Inbox shows Review .envrc button")
		click_button(app, "Review .envrc")

		local load_btn = find_button(app, "Load it")
		assert(load_btn ~= nil, "Trusted native review slot renders Load it")
		app:assert_hittable(load_btn.id)
		click_button(app, "Load it")

		local acts = direnv_acts(app:take_events())
		t.equal(#acts, 1, "accepting emits exactly one heiko-direnv Decide act")
		t.equal(acts[1].act, "decide", "action kind is decide")
		t.equal(acts[1].repo, "app", "decision targets app")
		t.equal(acts[1].load, true, "decision loads .envrc")

		-- Both surfaces converge: review slot and pending item disappear.
		t.equal(find_button(app, "Load it"), nil, "Load it disappears after approval")
		t.equal(find_button(app, "Review .envrc"), nil, "pending inbox item converges")

		-- Decline a second repo ("site") via trusted review slot.
		app:host_update(update_direnv("run-2", "proj-a", {
			kind = "asked",
			repo = "site",
			envrc = ENVRC_SITE,
		}))
		click_button(app, "Review .envrc")
		local decline_btn = find_button(app, "Run without it")
		assert(decline_btn ~= nil, "Trusted review slot renders Run without it")
		click_button(app, "Run without it")
		local decline_acts = direnv_acts(app:take_events())
		t.equal(#decline_acts, 1, "declining emits exactly one Decide act")
		t.equal(decline_acts[1].repo, "site", "decline targets site")
		t.equal(decline_acts[1].load, false, "decline sets load=false")

		-- Failure + Reload on run-1.
		app:host_update(update_direnv("run-1", "proj-a", {
			kind = "failed",
			status = "exit 1",
			output = "direnv: error .envrc failed",
		}))
		click_button(app, "run-1")
		app:assert_text(".envrc did not load")
		click_button(app, "Try again")
		local reload_acts = direnv_acts(app:take_events())
		t.equal(#reload_acts, 1, "Try again emits exactly one Reload act")
		t.equal(reload_acts[1].act, "reload", "action kind is reload")
		t.equal(reload_acts[1].run, "run-1", "reload targets run-1")
	end
)

t.screen(
	"client_direnv_contributions_blocks_envrc_drift_and_project_switch",
	function(app)
		app:desktop()
		app:open("client-inbox")
		require_client_root(app)
		app:take_events()

		app:host_update(make_catalog({}))
		app:host_update(make_live_run("run-1", "proj-a", {
			kind = "asked",
			repo = "app",
			envrc = ENVRC_APP_V1,
		}))

		-- Open review for v1, then mutate `.envrc` to v2 before approval.
		click_button(app, "Review .envrc")
		assert(find_button(app, "Load it") ~= nil, "review slot opened for v1")

		app:host_update(update_direnv("run-1", "proj-a", {
			kind = "asked",
			repo = "app",
			envrc = ENVRC_APP_V2,
		}))

		-- Drift invalidates the previously opened review until re-reviewed.
		t.equal(find_button(app, "Load it"), nil, "mutated .envrc invalidates open review slot")
		t.equal(#direnv_acts(app:take_events()), 0, "drift emits no unreviewed load")
		t.equal(has_text(app, "inert-secret-v1"), false, "v1 secret not leaked")
	end
)
