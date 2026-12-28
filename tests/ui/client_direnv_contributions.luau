-- Ported directory-environment contributions with trusted `.envrc` review (#374).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local find_button, click_button, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.has_text_substr, ui.assert_default_root

local empty = json.decode("[]")
local ENVRC_APP_V1 = "export API_TOKEN=inert-secret-v1\nuse flake\n"
local ENVRC_APP_V2 = "export API_TOKEN=inert-secret-v2\necho mutated\n"
local ENVRC_SITE = "export SITE_KEY=inert-site-secret\n"

local function make_catalog()
	return fixtures.catalog({
		projects = { { id = "proj-a", name = "Personal", repos = empty, hidden = false } },
		open_projects = { "proj-a" },
		plugin_data = {
			["heiko-direnv"] = {
				direnv = true,
				repos = {
					{ id = "app", name = "Application" },
					{ id = "site", name = "Website" },
				},
			},
		},
	})
end

local function make_live_run(id, project, direnv_record)
	local plugin_states = {}
	if direnv_record ~= nil then
		plugin_states["heiko-direnv"] = { now = direnv_record }
	end
	return {
		Run = fixtures.run({
			id = id,
			project = project,
			title = id,
			model = "gpt-6-luna",
			status = "Running",
			plugin_states = plugin_states,
			heads = {},
		}),
	}
end

local function update_direnv(run_id, project, record)
	return make_live_run(run_id, project, record)
end

t.screen("client_direnv_contributions_answers_one_review_per_repository_and_retries_failures", function(app)
	app:desktop()
	app:open("client-inbox")
	require_client_root(app)
	app:take_events()

	app:host_update(make_catalog())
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

	t.equal(#ui.find_buttons(app, "Load it"), 1, "duplicate requests share one review")
	local load_btn = find_button(app, "Load it")
	assert(load_btn ~= nil, "Trusted native review slot renders Load it")
	app:assert_hittable(load_btn.id)
	click_button(app, "Load it")

	local acts = ui.plugin_actions(app, "heiko-direnv")
	t.equal(#acts, 1, "accepting emits exactly one heiko-direnv Answer act")
	t.equal(acts[1].act, "answer")
	t.equal(acts[1].review.run, "run-1")
	t.equal(acts[1].review.repo, "app", "decision targets app")
	t.equal(acts[1].load, true, "decision loads .envrc")

	assert(find_button(app, "Load it") ~= nil, "waiting for confirmation from the host")
	for _, id in { "run-1", "run-2" } do
		app:host_update(update_direnv(id, "proj-a", { kind = "loaded" }))
	end
	t.equal(find_button(app, "Load it"), nil, "Load it disappears after approval")
	t.equal(find_button(app, "Review .envrc"), nil, "pending inbox item converges")

	-- Decline a second repo ("site") via trusted review slot.
	app:host_update(update_direnv("run-2", "proj-a", {
		kind = "asked",
		repo = "site",
		envrc = ENVRC_SITE,
	}))
	local decline_btn = find_button(app, "Run without it")
	assert(decline_btn ~= nil, "Trusted review slot renders Run without it")
	click_button(app, "Run without it")
	local decline_acts = ui.plugin_actions(app, "heiko-direnv")
	t.equal(#decline_acts, 1, "declining emits exactly one Answer act")
	t.equal(decline_acts[1].review.repo, "site", "decline targets site")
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
	local reload_acts = ui.plugin_actions(app, "heiko-direnv")
	t.equal(#reload_acts, 1, "Try again emits exactly one Reload act")
	t.equal(reload_acts[1].act, "reload", "action kind is reload")
	t.equal(reload_acts[1].run, "run-1", "reload targets run-1")
end)

t.screen("client_direnv_contributions_binds_answers_to_the_current_preview", function(app)
	app:desktop()
	app:open("client-inbox")
	require_client_root(app)
	app:take_events()

	app:host_update(make_catalog())
	app:host_update(make_live_run("run-1", "proj-a", {
		kind = "asked",
		repo = "app",
		envrc = ENVRC_APP_V1,
	}))

	-- Open review for v1, then mutate `.envrc` to v2 before approval.
	assert(find_button(app, "Load it") ~= nil, "review slot opened for v1")

	app:host_update(update_direnv("run-1", "proj-a", {
		kind = "asked",
		repo = "app",
		envrc = ENVRC_APP_V2,
	}))

	t.equal(#ui.plugin_actions(app, "heiko-direnv"), 0, "drift emits no unreviewed load")
	t.equal(has_text(app, "inert-secret-v1"), false, "old preview cleared")
	assert(has_text(app, "inert-secret-v2"), "the replacement preview is visible")
	click_button(app, "Load it")
	local acts = ui.plugin_actions(app, "heiko-direnv")
	t.equal(#acts, 1)
	t.equal(acts[1].review.repo, "app")
	t.equal(acts[1].review.run, "run-1")
	assert(#acts[1].review.revision > 0)
end)
