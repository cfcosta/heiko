-- Ported Agents settings pane with validated choices (#365).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local click_button, has_text, require_client_root =
	ui.click_button, ui.has_text, ui.assert_default_root

local empty = json.decode("[]")
local LONG_MODEL = "provider-namespace/very-long-reasoning-model-identifier-2026-preview"

local function make_catalog(models, default_model, global_settings, project_settings)
	local catalog = {
		agent = "coder",
		plugins = { { name = "heiko-agents", description = "Agents", ui = true } },
		projects = {
			{ id = "heiko", name = "heiko", repos = empty, hidden = false },
			{ id = "agent-proj", name = "agent-proj", repos = empty, hidden = false },
		},
		repos = empty,
		open_projects = { "heiko" },
		closed_runs = empty,
		store = { path = "", size = "", sample_query = "" },
		pull_requests = false,
		checkout = "Unknown",
		plugin_data = {
			["heiko-agents"] = {
				agents = empty,
				models = models,
				default_model = default_model,
			},
		},
		plugin_settings = {
			["heiko-agents"] = global_settings,
		},
		models = {
			options = empty,
			settings = { hidden = empty },
			agents = empty,
			access = { label = "", signed_in = false },
		},
	}
	if project_settings ~= nil then
		catalog.project_plugin_settings = {
			["agent-proj"] = {
				["heiko-agents"] = project_settings,
			},
		}
	end
	return { Catalog = catalog }
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_agent_settings " .. mode .. " selects offered choices, preserves neighbors, wraps long labels, and refreshes models",
		function(app)
			app[mode](app)
			local min_x = mode == "desktop" and 244 or nil
			local models = { "gpt-6-luna", "gpt-6.2-sol", LONG_MODEL }
			local stored = {
				model = "gpt-6-luna",
				effort = "low",
				daily_cap = 1000000,
				window_secs = 30,
				extra_today = 123456,
				extra_day = "2026-12-13",
			}

			app:open("client-inbox")
			app:open("page:heiko-agents/settings")
			app:host_update(make_catalog(models, "gpt-6-luna", stored, nil))
			app:take_events()
			require_client_root(app)
			app:assert_layout_clean()

			-- All 4 row labels and captions from pane.rs are rendered.
			t.equal(has_text(app, "Model", min_x), true, "Model label")
			t.equal(has_text(app, "What its turns run on.", min_x), true, "Model caption")
			t.equal(has_text(app, "Effort", min_x), true, "Effort label")
			t.equal(has_text(app, "How hard each turn thinks.", min_x), true, "Effort caption")
			t.equal(has_text(app, "Most it may use a day", min_x), true, "Daily cap label")
			t.equal(
				has_text(app, "At the cap it stops until tomorrow, or until you allow more.", min_x),
				true,
				"Daily cap caption"
			)
			t.equal(has_text(app, "Gather events for", min_x), true, "Window label")
			t.equal(
				has_text(app, "An event waits this long for others, so a burst is one turn.", min_x),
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

			for _, step in ipairs(steps) do
				click_button(app, step.label, min_x)
				local writes = ui.events(app, "PluginSettings")
				t.equal(#writes, 1, "one PluginSettings event for " .. step.field)
				t.equal(writes[1].plugin, "heiko-agents")
				assert(
					writes[1].project == nil or writes[1].project == json.decode("null"),
					"global scope emits null project"
				)
				t.equal(writes[1].settings[step.field], step.expected, "updated " .. step.field)
				t.equal(writes[1].settings.extra_today, 123456, "extra_today preserved")
				t.equal(writes[1].settings.extra_day, "2026-12-13", "extra_day preserved")
				for _, neighbor in ipairs({ "model", "effort", "daily_cap", "window_secs" }) do
					if neighbor ~= step.field then
						t.equal(writes[1].settings[neighbor], stored[neighbor], neighbor .. " preserved")
					end
				end

				stored = writes[1].settings
				app:host_update(make_catalog(models, "gpt-6-luna", stored, nil))
				app:assert_layout_clean()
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

t.screen("client_agent_settings handles project scope and ignores stale failure for another change", function(app)
	app:desktop()
	local min_x = 244
	local models = { "gpt-6-luna", "gpt-6.2-sol" }
	local global_settings = {
		model = "gpt-6-luna",
		effort = "low",
		daily_cap = 1000000,
		window_secs = 30,
	}
	local project_settings = {
		model = "gpt-6.2-sol",
		effort = "medium",
		daily_cap = 500000,
		window_secs = 60,
	}

	app:open("client-inbox")
	app:open("page:heiko-agents/settings?project=agent-proj")
	app:host_update(make_catalog(models, "gpt-6-luna", global_settings, project_settings))
	app:take_events()
	require_client_root(app)
	app:assert_layout_clean()
	t.equal(has_text(app, "✓ gpt-6.2-sol", min_x), true, "project model active")
	t.equal(has_text(app, "✓ medium", min_x), true, "project effort active")

	-- Stale failure for another change must not mutate or emit duplicate actions.
	app:host_update({
		PluginActionFinished = {
			plugin = "heiko-agents",
			request = "unrelated-change-99",
			error = "stale failure for another change",
		},
	})
	ui.quiet(app)
	t.equal(has_text(app, "stale failure for another change", min_x), false, "stale failure not shown")
	t.equal(has_text(app, "✓ gpt-6.2-sol", min_x), true, "valid selection preserved")
	t.equal(has_text(app, "✓ medium", min_x), true, "valid effort preserved")

	-- Selecting a choice on project scope emits PluginSettings with project = "agent-proj".
	click_button(app, "high", min_x)
	local writes = ui.events(app, "PluginSettings")
	t.equal(#writes, 1, "one project PluginSettings event")
	t.equal(writes[1].plugin, "heiko-agents")
	t.equal(writes[1].project, "agent-proj")
	t.equal(writes[1].settings.effort, "high")
	t.equal(writes[1].settings.model, "gpt-6.2-sol")
	t.equal(writes[1].settings.daily_cap, 500000)
	t.equal(writes[1].settings.window_secs, 60)
end)
