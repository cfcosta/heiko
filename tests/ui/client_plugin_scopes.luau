-- A package can be configured per owner without exposing private paths.
local t = require("heiko").test
local ui = require("ui")
local fixtures = require("fixtures")
local button = ui.only_hittable_button
local visible_text = ui.visible_text
local empty = json.decode("[]")

local function publish(app)
	local plugins = {
			{ name = "heiko-luau-plugins", description = "Luau plugins", ui = true },
		}
	app:host_update(fixtures.catalog({
		plugins = plugins,
		slots = empty,
		owners = fixtures.owners({
			{ id = fixtures.scope("alpha"), name = "Acme" },
			{ id = fixtures.scope("beta"), name = "Acme API" },
			{ id = "personal", name = "Plugins" },
		}),
		plugin_data = {
			["heiko-luau-plugins"] = {
				plugins = {
					{
						name = "todo-helper",
						description = "Tracks todos",
						version = "1.0.0",
						state = fixtures.active_package("todo-helper"),
						tests = {
							{ file = "tests/todo.luau", name = "adds item", passed = true },
						},
					},
				},
			},
		},
		repos = {
			{
				id = "bookshop",
				name = "bookshop",
				path = "/home/alice/secret/bookshop",
			},
		},
	}))
end

t.screen(
	"client_plugin_scopes_separates_owner_settings_from_checkout_paths",
	function(app)
		for _, size in { { 1440, 900 }, { 390, 844 } } do
			app:resize(size[1], size[2])
			app:open("client-inbox")
			app:open("plugins-yours")
			publish(app)
			app:assert_layout_clean()
			app:click(button(app, "Open todo-helper 1.0.0"))
			app:assert_layout_clean()
			app:assert_text("Applies to")
			app:assert_text("Everywhere")
			app:assert_text("Acme")
			app:assert_text("Acme API")

			local detail_text = visible_text(app)
			assert(
				string.find(detail_text, "/home/alice/secret/bookshop", 1, true) == nil,
				"private workspace path leaked"
			)

			app:click(button(app, "Acme API", size[1] >= 720 and 244 or nil))
			app:assert_layout_clean()

			app:click(button(app, "Your plugins"))
			app:assert_layout_clean()

		end
	end
)
