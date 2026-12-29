-- Per-repository direnv Settings pane (#442).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local has_text, require_client_root = ui.has_text, ui.assert_default_root

local empty = json.decode("[]")

local function make_catalog(repos, decisions, installed)
	return fixtures.catalog({
		plugins = { { name = "heiko-direnv", description = "direnv", ui = true } },
		plugin_data = {
			["heiko-direnv"] = { repos = repos, direnv = installed ~= false },
		},
		settings = { overrides = {}, defaults = {
			["heiko-direnv"] = { repos = decisions },
		} },
	})
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_direnv_settings " .. mode .. " distinguishes similar repo names, persists on reopen, using stable IDs",
		function(app)
			app[mode](app)
			local min_x = mode == "desktop" and 244 or nil
			local repos = {
				{ id = "repo-service-1", name = "service" },
				{ id = "repo-service-2", name = "service" },
				{ id = "repo-beta-1", name = "worker" },
			}
			local decisions = {
				["repo-service-1"] = false,
				["repo-service-2"] = true,
				["repo-beta-1"] = false,
			}

			app:open("client-inbox")
			app:open("page:heiko-direnv/settings")
			app:host_update(make_catalog(repos, decisions))
			app:take_events()
			require_client_root(app)
			app:assert_layout_clean()

			-- Client owns pane; legacy native plugin-settings-child must not be mounted.
			ui.assert_not_hittable(app, "plugin-settings-child", "legacy settings_pane callback must not own pane")

			t.equal(has_text(app, "direnv", min_x), true, "direnv heading rendered")
			t.equal(has_text(app, "service", min_x), true, "service label rendered")

			-- Click first similar-named row (disabled) -> enables repo-service-1 only.
			local first_btn = ui.find_button(app, "service: disabled", min_x)
			assert(first_btn ~= nil, "first service toggle rendered")
			app:assert_hittable(first_btn.id)
			app:click(first_btn.id)
			local first = ui.plugin_actions(app, "heiko-direnv")
			t.equal(#first, 1, "one decision emitted for repo-service-1")
			t.equal(first[1].act, "decide")
			t.equal(first[1].repo, "repo-service-1")
			t.equal(first[1].load, true)

			-- Persist decision, leave and reopen pane -> saved state persists, sibling unchanged.
			decisions["repo-service-1"] = true
			app:host_update(make_catalog(repos, decisions))
			app:open("client-inbox")
			app:open("page:heiko-direnv/settings")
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
			local second = ui.plugin_actions(app, "heiko-direnv")
			t.equal(#second, 1, "one decision emitted for repo-service-2")
			t.equal(second[1].act, "decide")
			t.equal(second[1].repo, "repo-service-2")
			t.equal(second[1].load, false)

			app:open("page:heiko-direnv/settings")
			app:take_events()
			require_client_root(app)
			app:assert_layout_clean()
			t.equal(has_text(app, "worker", min_x), true, "third repository present")
			local worker_btn = ui.find_button(app, "worker: disabled", min_x)
			assert(worker_btn ~= nil, "worker toggle rendered")
			app:assert_hittable(worker_btn.id)
		end
	)
end

t.screen("client_direnv_settings renders empty and missing-loader states without toggles", function(app)
	app:desktop()
	local min_x = 244

	app:open("client-inbox")
	app:open("page:heiko-direnv/settings")
	app:host_update(make_catalog({
		{ id = "repo-a", name = "alpha" },
		{ id = "repo-b", name = "beta" },
	}, { ["repo-a"] = false, ["repo-b"] = false }, false))
	app:take_events()
	require_client_root(app)
	app:assert_layout_clean()
	t.equal(has_text(app, "direnv is not installed.", min_x), true, "missing loader notice shown")
	ui.assert_not_hittable(app, "direnv-settings-repo-repo-a", "no toggle when direnv unavailable")
	ui.assert_not_hittable(app, "direnv-settings-repo-repo-b", "no toggle when direnv unavailable")

	app:host_update(make_catalog(empty, {}))
	app:take_events()
	require_client_root(app)
	app:assert_layout_clean()
	t.equal(has_text(app, "No repositories are registered.", min_x), true, "empty state shown")
end)
