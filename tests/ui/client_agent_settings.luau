-- Ported Agents settings pane with validated choices (#365).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local click_button, has_text, require_client_root = ui.click_button, ui.has_text, ui.assert_default_root

local empty = json.decode("[]")
local LONG_MODEL = "provider-namespace/very-long-reasoning-model-identifier-2026-preview"

local function make_catalog(models, default_model, global_settings, person)
	local catalog = {
		plugins = { { name = "heiko-agents", description = "Agents", ui = true } },
		owners = fixtures.owners({
			{ id = "agent-0199b283-f06a-722b-8c75-476700ee1000", name = "heiko" },
		}),
		plugin_data = {
			["heiko-agents"] = {
				agents = empty,
				models = models,
				default_model = default_model,
			},
		},
		settings = { overrides = {}, defaults = {
			["heiko-agents"] = global_settings,
		} },
	}
	if person ~= nil then
		catalog.owners = fixtures.owners({ { id = fixtures.scope("alpha"), name = "alpha" } })
		catalog.plugin_data["heiko-agents"].agents = {
			{
				id = fixtures.actor("alpha"),
				name = "alpha",
				purpose = "Label PRs",
				status = { state = "waiting" },
				triggers = empty,
				used_today = 0,
				grant = { since = 86400, tokens = 0 },
				queued = 0,
				model = person.model,
				effort = person.effort,
				daily_cap = person.daily_cap,
				window_secs = person.window_secs,
			},
		}
	end
	return fixtures.catalog(catalog)
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_agent_settings "
			.. mode
			.. " selects offered choices, preserves neighbors, wraps long labels, and refreshes models",
		function(app)
			app[mode](app)
			local min_x = mode == "desktop" and 244 or nil
			local models = { "gpt-6-luna", "gpt-6.2-sol", LONG_MODEL }
			local stored = {
				model = "gpt-6-luna",
				effort = "low",
				daily_cap = 1000000,
				window_secs = 30,
			}

			app:open("client-home")
			app:open("page:heiko-agents/settings")
			app:host_update(make_catalog(models, "gpt-6-luna", stored, nil))
			app:take_events()
			require_client_root(app)
			app:assert_layout_clean()

			-- Every preference explains its unit or effect.
			t.equal(has_text(app, "Model", min_x), true, "Model label")
			t.equal(has_text(app, "The model this agent uses for new requests.", min_x), true, "Model caption")
			t.equal(has_text(app, "Effort", min_x), true, "Effort label")
			t.equal(has_text(app, "Higher effort gives the model more time to reason.", min_x), true, "Effort caption")
			t.equal(has_text(app, "Daily token limit", min_x), true, "Daily cap label")
			t.equal(
				has_text(app, "At the limit, the agent pauses until tomorrow or until you allow more.", min_x),
				true,
				"Daily cap caption"
			)
			t.equal(has_text(app, "Group incoming events", min_x), true, "Window label")
			t.equal(
				has_text(app, "Wait this long to handle related updates together.", min_x),
				true,
				"Window caption"
			)

			-- Select a long model label, an effort, a daily cap, and a window in turn.
			local steps = {
				{ label = LONG_MODEL, field = "model", expected = LONG_MODEL },
				{ label = "high", field = "effort", expected = "high" },
				{ label = "5M", field = "daily_cap", expected = 5000000 },
				{ label = "5 min", field = "window_secs", expected = 300 },
			}

			-- All four clicks use the same catalog. Each action carries just one field.
			for _, step in ipairs(steps) do
				click_button(app, step.label, min_x)
			end
			local events = app:take_events()
			t.equal(#ui.pick(events, "PluginSettings"), 0)
			local writes = ui.pick(events, "PluginAct")
			t.equal(#writes, #steps)
			for i, step in ipairs(steps) do
				t.equal(writes[i].plugin, "heiko-agents")
				t.equal(writes[i].action, { act = "defaults", change = { field = step.field, value = step.expected } })
				stored[step.field] = step.expected
			end
			app:host_update(make_catalog(models, "gpt-6-luna", stored, nil))
			app:assert_layout_clean()
			for _, step in ipairs(steps) do
				t.equal(has_text(app, "✓ " .. step.label, min_x), true, "active marker moved to " .. step.label)
			end

			-- Refreshed model list updates choices cleanly.
			stored.model = "gpt-6.3-nova"
			app:host_update(make_catalog({ "gpt-6.3-nova", "claude-4.5-sonnet" }, "gpt-6.3-nova", stored, nil))
			app:assert_layout_clean()
			t.equal(has_text(app, "✓ gpt-6.3-nova", min_x), true, "refreshed active model rendered")
			t.equal(has_text(app, "claude-4.5-sonnet", min_x), true, "refreshed peer model rendered")
			t.equal(has_text(app, "gpt-6-luna", min_x), false, "removed model absent")
		end
	)
end

local function change_access(app, label)
	local id = assert(ui.button_id(app, label), "missing permission " .. label)
	app:scroll_into_view(id)
	ui.click(app, id)
end

t.screen("client_agent_settings grants and revokes one agent's repository access", function(app)
	app:desktop()
	local agent = fixtures.actor("alpha")
	local settings = { model = "gpt-6-luna", effort = "low", daily_cap = 1000000, window_secs = 30 }
	local function refresh(version, allowed)
		local update = make_catalog({ settings.model }, settings.model, settings, settings)
		update.Catalog.repos = {
			{
				id = "repo-1",
				name = "acme/api",
				agent_access = {
					registration = "32847871-aa92-43fa-84e6-2ff3eca73f24",
					version = version,
					grants = { checkout = allowed },
				},
			},
		}
		app:host_update(update)
	end

	local initial = "8b984bd1-2325-4f28-a310-d6c26507c4fc"
	local granted = "14afd492-a059-4b88-8225-c4ec08278bdc"
	app:open("client-home")
	refresh(initial, {})
	app:open("page:heiko-agents/settings?owner=" .. fixtures.scope("alpha"))
	app:take_events()
	require_client_root(app)
	app:assert_layout_clean()

	t.equal(has_text(app, "Manage repositories", 244), true)
	change_access(app, "acme/api · Local changes · Off")
	t.equal(ui.events(app, "AgentRepository"), {
		{ scope = "registered", agent = agent, repo = "repo-1", permission = "checkout", version = initial, allow = true },
	})

	refresh(granted, { [agent] = "497c3364-985f-4b3c-ba19-96dc9afa2dd0" })
	change_access(app, "acme/api · Local changes · On")
	t.equal(ui.events(app, "AgentRepository"), {
		{ scope = "registered", agent = agent, repo = "repo-1", permission = "checkout", version = granted, allow = false },
	})

	refresh("256a4251-5d53-4065-8cee-c76dde8bb53c", {})
	t.equal(has_text(app, "acme/api · Local changes · Off", 244), true)
	t.equal(has_text(app, "acme/api", 244), true)
end)

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("client_agent_settings " .. mode .. " controls GitHub reads, publishing and merging independently", function(app)
		app[mode](app)
		local min_x = mode == "desktop" and 244 or nil
		local agent = fixtures.actor("alpha")
		local settings = { model = "gpt-6-luna", effort = "low", daily_cap = 1000000, window_secs = 30 }
		local function refresh(version, permission, forge_id, another)
			local grants = { checkout = { [agent] = "38e80a48-898b-4afe-93bb-eb249763348c" } }
			if permission then
				grants[permission] = { [agent] = "497c3364-985f-4b3c-ba19-96dc9afa2dd0" }
			end
			local update = make_catalog({ settings.model }, settings.model, settings, settings)
			update.Catalog.repos = {
				{
					id = "repo-1",
					name = "api",
					origin = { forge = forge_id or "github", remote = "acme/api" },
					agent_access = {
						registration = "32847871-aa92-43fa-84e6-2ff3eca73f24",
						version = version,
						grants = grants,
					},
				},
			}
			if another then
				table.insert(update.Catalog.repos, {
					id = "repo-2", name = "api-2",
					origin = { forge = "github", remote = "other/api" },
					agent_access = {
						registration = "d885741d-dae9-495f-9f26-46923e1e923c",
						version = another,
						grants = {},
					},
				})
			end
			app:host_update(update)
		end
		local read_id = "042917ca-3a22-4a6e-953f-f6370977b82b"
		local initial = "8b984bd1-2325-4f28-a310-d6c26507c4fc"
		local granted = "14afd492-a059-4b88-8225-c4ec08278bdc"
		app:open("client-home")
		local no_clone = make_catalog({ settings.model }, settings.model, settings, settings)
		app:host_update(no_clone)
		app:open("page:heiko-agents/settings?owner=" .. fixtures.scope("alpha"))
		app:take_events()
		app:scroll_into_view("agent-github-remote")
		ui.click(app, "agent-github-remote")
		app:type("acme/")
		t.equal(has_text(app, "Expected a repository name of the form owner/name", min_x), true)
		t.equal(#ui.events(app, "AgentRepository"), 0)
		app:type("tools")
		app:assert_layout_clean()
		change_access(app, "acme/tools · Read GitHub · Off")
		local addition = ui.events(app, "AgentRepository")
		t.equal(#addition, 1)
		t.equal(addition[1].scope, "github")
		t.equal(addition[1].agent, agent)
		t.equal(addition[1].remote, "acme/tools")
		t.equal(addition[1].action.kind, "grant")
		no_clone.Catalog.github_reads = { [agent] = { version = initial, grants = { ["acme/tools"] = { read = read_id } } } }
		app:host_update(no_clone)
		change_access(app, "acme/tools · Read GitHub · On")
		t.equal(ui.events(app, "AgentRepository"), {
			{ scope = "github", agent = agent, remote = "acme/tools", capability = "read", action = { kind = "revoke", version = read_id } },
		})
		refresh(initial, nil, "another")
		require_client_root(app)
		t.equal(has_text(app, "Manage repositories", min_x), true)
		t.equal(has_text(app, "acme/api", min_x), false)
		t.equal(has_text(app, "Open pull requests", min_x), false)
		t.equal(has_text(app, "Merge pull requests", min_x), false)
		t.equal(has_text(app, "api · Local changes · On", min_x), true)
		app:scroll_into_view(assert(ui.button_id(app, "Manage repositories", min_x)))
		click_button(app, "Manage repositories", min_x)
		app:assert_route("Repositories")
		app:assert_visible("Add a repository")
		app:open("page:heiko-agents/settings?owner=" .. fixtures.scope("alpha"))
		refresh(initial)
		app:assert_layout_clean()
		t.equal(has_text(app, "Manage repositories", min_x), true)
		t.equal(has_text(app, "acme/api", min_x), true)
		t.equal(has_text(app, "Local name · api", min_x), true)
		local function toggle(label, permission, version, allow)
			t.equal(has_text(app, "acme/api · Local changes · On", min_x), true)
			change_access(app, "acme/api · " .. label .. (if allow then " · Off" else " · On"))
			t.equal(ui.events(app, "AgentRepository"), {
				{ scope = "registered", agent = agent, repo = "repo-1", permission = permission, version = version, allow = allow },
			})
		end
		for _, choice in {
			{ "Open pull requests", "github_publish" },
			{ "Merge pull requests", "github_merge" },
		} do
			local label, permission = choice[1], choice[2]
			t.equal(has_text(app, label, min_x), true)
			toggle(label, permission, initial, true)
			refresh(granted, permission)
			toggle(label, permission, granted, false)
			refresh(initial)
			t.equal(has_text(app, "acme/api · " .. label .. " · Off", min_x), true)
		end

		-- Two clones have the same short name. Choose the second without
		-- granting anything to the first or trusting their display order.
		refresh(initial, nil, nil, granted)
		app:assert_layout_clean()
		t.equal(has_text(app, "Local name · api-2", min_x), true)
		change_access(app, "other/api · Local changes · Off")
		t.equal(ui.events(app, "AgentRepository"), {
			{ scope = "registered", agent = agent, repo = "repo-2", permission = "checkout", version = granted, allow = true },
		})
	end)
end

t.screen("client_agent_settings edits one agent and ignores stale failure for another change", function(app)
	app:desktop()
	local min_x = 244
	local models = { "gpt-6-luna", "gpt-6.2-sol" }
	local global_settings = {
		model = "gpt-6-luna",
		effort = "low",
		daily_cap = 1000000,
		window_secs = 30,
	}
	local person = {
		model = "gpt-6.2-sol",
		effort = "medium",
		daily_cap = 500000,
		window_secs = 60,
	}

	app:open("client-home")
	app:host_update(make_catalog(models, "gpt-6-luna", global_settings, person))
	app:open("page:heiko-agents/settings?owner=" .. fixtures.scope("alpha"))
	app:take_events()
	require_client_root(app)
	app:assert_layout_clean()
	t.equal(has_text(app, "✓ gpt-6.2-sol", min_x), true, "agent model active")
	t.equal(has_text(app, "✓ medium", min_x), true, "agent effort active")

	-- Stale failure for another change must not mutate or emit duplicate actions.
	app:host_update({
		PluginActionFinished = {
			plugin = "heiko-agents",
			request = "8b984bd1-2325-4f28-a310-d6c26507c4fc",
			error = "stale failure for another change",
		},
	})
	ui.quiet(app)
	t.equal(has_text(app, "stale failure for another change", min_x), false, "stale failure not shown")
	t.equal(has_text(app, "✓ gpt-6.2-sol", min_x), true, "valid selection preserved")
	t.equal(has_text(app, "✓ medium", min_x), true, "valid effort preserved")

	click_button(app, "high", min_x)
	local events = app:take_events()
	t.equal(#ui.pick(events, "PluginSettings"), 0)
	local writes = ui.pick(events, "PluginAct")
	t.equal(#writes, 1)
	t.equal(writes[1].plugin, "heiko-agents")
	t.equal(
		writes[1].action,
		{ act = "for", agent = fixtures.actor("alpha"), operation = { configure = { field = "effort", value = "high" } } }
	)
end)
