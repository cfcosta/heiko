-- Per-repository direnv Settings pane (#442).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local has_text, require_client_root = ui.has_text, ui.assert_default_root

local empty = json.decode("[]")
local SECRET_CANARY = "DIRENV_SECRET_CANARY_442=hunter2-never-leak"

local function make_catalog(projects_spec, decisions)
	local projects = {}
	local repos = {}
	for _, spec in ipairs(projects_spec) do
		local envrc = {}
		local labels = {}
		local digests = {}
		local repo_ids = {}
		for _, repo in ipairs(spec.repos) do
			table.insert(envrc, repo.id)
			table.insert(repo_ids, repo.id)
			labels[repo.id] = repo.label
			if repo.digest then
				digests[repo.id] = repo.digest
			end
			table.insert(repos, {
				id = repo.id,
				project = spec.id,
				name = repo.label,
				path = "/tmp/fake/" .. repo.id,
			})
		end
		table.insert(projects, {
			id = spec.id,
			name = spec.id,
			repos = if #repo_ids == 0 then empty else repo_ids,
			hidden = false,
			plugins = {
				["heiko-direnv"] = {
					envrc = if #envrc == 0 then empty else envrc,
					direnv = spec.direnv,
					digests = digests,
					labels = labels,
				},
			},
		})
	end
	return {
		Catalog = {
			agent = "coder",
			plugins = { { name = "heiko-direnv", description = "direnv", ui = true } },
			projects = projects,
			repos = if #repos == 0 then empty else repos,
			open_projects = { "proj-alpha" },
			closed_runs = empty,
			store = { path = "", size = "", sample_query = "" },
			pull_requests = false,
			checkout = "Unknown",
			plugin_data = {},
			plugin_settings = {
				["heiko-direnv"] = {
					repos = decisions,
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

local function take_direnv_decisions(app)
	local out = {}
	for _, act in ipairs(ui.events(app, "PluginAct")) do
		if act.plugin == "heiko-direnv" then
			table.insert(out, act.action)
		end
	end
	return out
end

local function assert_no_canary(app)
	for _, el in ipairs(app:elements()) do
		assert(not string.find(el.text, SECRET_CANARY, 1, true), "secret canary leaked into text")
		assert(not string.find(el.id, SECRET_CANARY, 1, true), "secret canary leaked into id")
	end
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_direnv_settings " .. mode .. " distinguishes similar repo names, persists on reopen, and honors scopes",
		function(app)
			app[mode](app)
			local min_x = mode == "desktop" and 244 or nil
			local projects = {
				{
					id = "proj-alpha",
					direnv = true,
					repos = {
						{ id = "repo-service-1", label = "service", digest = "digest-a1" },
						{ id = "repo-service-2", label = "service", digest = "digest-a2" },
					},
				},
				{
					id = "proj-beta",
					direnv = true,
					repos = {
						{ id = "repo-beta-1", label = "worker", digest = "digest-b1" },
					},
				},
			}
			local decisions = {
				["repo-service-1"] = false,
				["repo-service-2"] = true,
				["repo-beta-1"] = false,
			}

			app:open("client-inbox")
			app:open("page:heiko-direnv/settings?project=proj-alpha")
			app:host_update(make_catalog(projects, decisions))
			app:take_events()
			require_client_root(app)
			app:assert_layout_clean()
			assert_no_canary(app)

			-- Client owns pane; legacy native plugin-settings-child must not be mounted.
			ui.assert_not_hittable(app, "plugin-settings-child", "legacy settings_pane callback must not own pane")

			-- Project scope shows only proj-alpha repos, not proj-beta.
			t.equal(has_text(app, "direnv", min_x), true, "direnv heading rendered")
			t.equal(has_text(app, "service", min_x), true, "service label rendered")
			t.equal(has_text(app, "worker", min_x), false, "out-of-scope project repo hidden")

			-- Click first similar-named row (disabled) -> enables repo-service-1 only.
			local first_btn = ui.find_button(app, "service: disabled", min_x)
			assert(first_btn ~= nil, "first service toggle rendered")
			app:assert_hittable(first_btn.id)
			app:click(first_btn.id)
			local first = take_direnv_decisions(app)
			t.equal(#first, 1, "one decision emitted for repo-service-1")
			t.equal(first[1].act, "decide")
			t.equal(first[1].repo, "repo-service-1")
			t.equal(first[1].load, true)

			-- Persist decision, leave and reopen pane -> saved state persists, sibling unchanged.
			decisions["repo-service-1"] = true
			app:host_update(make_catalog(projects, decisions))
			app:open("client-inbox")
			app:open("page:heiko-direnv/settings?project=proj-alpha")
			app:take_events()
			require_client_root(app)
			app:assert_layout_clean()

			-- Click second similar-named row -> disables repo-service-2 only.
			local enabled_btns = {}
			for _, el in ipairs(app:elements()) do
				if el.kind == "button" and el.text == "service: enabled" and (min_x == nil or el.x >= min_x) then
					table.insert(enabled_btns, el)
				end
			end
			t.equal(#enabled_btns, 2, "both service toggles enabled after persist")
			app:assert_hittable(enabled_btns[2].id)
			app:click(enabled_btns[2].id)
			local second = take_direnv_decisions(app)
			t.equal(#second, 1, "one decision emitted for repo-service-2")
			t.equal(second[1].act, "decide")
			t.equal(second[1].repo, "repo-service-2")
			t.equal(second[1].load, false)

			-- All-project scope lists both proj-alpha and proj-beta repositories.
			app:open("page:heiko-direnv/settings")
			app:take_events()
			require_client_root(app)
			app:assert_layout_clean()
			t.equal(has_text(app, "worker", min_x), true, "all-project scope lists proj-beta repo")
			local worker_btn = ui.find_button(app, "worker: disabled", min_x)
			assert(worker_btn ~= nil, "all-project scope renders worker toggle")
			app:assert_hittable(worker_btn.id)
		end
	)
end

t.screen("client_direnv_settings renders empty and missing-loader states without toggles", function(app)
	app:desktop()
	local min_x = 244

	-- Missing loader disables switches across selected projects.
	app:open("client-inbox")
	app:open("page:heiko-direnv/settings")
	app:host_update(make_catalog({
		{
			id = "proj-alpha",
			direnv = true,
			repos = { { id = "repo-a", label = "alpha", digest = "d1" } },
		},
		{
			id = "proj-beta",
			direnv = false,
			repos = { { id = "repo-b", label = "beta", digest = "d2" } },
		},
	}, { ["repo-a"] = false, ["repo-b"] = false }))
	app:take_events()
	require_client_root(app)
	app:assert_layout_clean()
	t.equal(has_text(app, "direnv is not installed.", min_x), true, "missing loader notice shown")
	ui.assert_not_hittable(app, "direnv-settings-repo-proj-alpha-repo-a", "no toggle when direnv unavailable")
	ui.assert_not_hittable(app, "direnv-settings-repo-proj-beta-repo-b", "no toggle when direnv unavailable")

	-- Empty state when no repository has an .envrc.
	app:host_update(make_catalog({
		{
			id = "proj-alpha",
			direnv = true,
			repos = empty,
		},
	}, {}))
	app:take_events()
	require_client_root(app)
	app:assert_layout_clean()
	t.equal(has_text(app, "No repository has an .envrc.", min_x), true, "empty state shown")
end)
