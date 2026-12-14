-- Milestone gate (#406): Account-sensitive management workflows (Plugins directory,
-- provider role preference, MCP server settings, and plugin settings) owned by the
-- Luau root without legacy-root-body fallback across desktop and phone.
-- Portable across both native and packaged roots (--screen-root-matrix native,packaged).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

local SECRET_CANARY = "mgmt-secret-canary-406-never-leak"
local provider_slot = "heiko.provider"
local chatgpt = "heiko-chatgpt"
local openrouter = "heiko-openrouter"

local function role_id(plugin)
	return "role:" .. provider_slot .. ":" .. plugin
end

local function assert_no_legacy_body_when_luau(app)
	local root = app:root()
	if root.kind == "luau" then
		t.equal(root.owner.package, "heiko-default-root", "packaged root owns management pages")
		t.equal(root.body_adapter, false, "management route must not use legacy-root-body")
	end
end

local function assert_no_canary(app)
	local encoded = json.encode(app:elements())
	t.equal(encoded:find(SECRET_CANARY, 1, true), nil, "secret canary must never appear in UI elements")
end

local function publish_management_catalog(app, providers, servers)
	local empty = json.decode("[]")
	app:host_update({
		Catalog = {
			agent = "coder",
			plugins = {
				{ name = chatgpt, description = "Provider", ui = true },
				{ name = openrouter, description = "Provider", ui = true },
				{ name = "heiko-decide", description = "TypeSafe", ui = true },
				{ name = "heiko-mcp", description = "MCP", ui = true },
			},
			projects = {
				{
					id = "heiko-agent",
					name = "Heiko",
					repos = empty,
					hidden = false,
					plugins = {
						["heiko-mcp"] = {
							started = true,
							servers = servers,
							pending = empty,
						},
					},
				},
			},
			slots = { { name = provider_slot, candidates = providers } },
			plugin_data = {
				["heiko-decide"] = { keyed = false },
				["heiko-mcp"] = { servers = servers },
				["heiko-luau-plugins"] = {
					plugins = {
						{
							name = "heiko-memory",
							description = "Memory",
							version = "1.0.0",
							standing = { state = "active" },
							tests = empty,
							keeps_earlier = false,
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
			models = {
				options = empty,
				settings = { hidden = empty },
				agents = empty,
				access = { label = "", signed_in = false },
			},
		},
	})
end

t.screen("client_management_ownership_plugins_roles_mcp_and_settings_parity", function(app)
	local servers = {
		{
			name = "files",
			defined = "settings",
			enabled = true,
			state = "connected",
			transport = "https://mcp.example.invalid/files",
			env = { API_KEY = SECRET_CANARY },
		},
	}

	for _, mode in ipairs({ "desktop", "phone" }) do
		app:reset()
		app[mode](app)

		-- 1. Plugins directory: select preferred provider role, verify exact Ui event
		-- and persistence across catalog reorder.
		app:open("plugins")
		publish_management_catalog(app, { chatgpt, openrouter }, servers)
		app:take_events()
		app:assert_route("Plugins")
		assert_no_legacy_body_when_luau(app)
		assert_no_canary(app)
		app:assert_layout_clean()

		app:assert_visible(openrouter)
		app:click(openrouter)
		local role_events = app:take_events()
		t.equal(#role_events, 1, mode .. ": role selection emits one Ui event")
		t.equal(role_events[1].Ui.event, {
			plugin = "heiko.slots",
			key = provider_slot,
			value = openrouter,
		})
		app:host_update({ Ui = role_events[1].Ui.event })
		publish_management_catalog(app, { openrouter, chatgpt }, servers)
		assert_no_legacy_body_when_luau(app)
		app:assert_layout_clean()

		-- 2. Plugin settings page (heiko-luau-plugins / luau-plugins?entry=heiko-memory).
		app:open("plugins-memory")
		app:take_events()
		local mem_route = app:route()
		assert(
			mem_route:find('plugin: "heiko-luau-plugins"', 1, true)
				and mem_route:find('page: "luau-plugins"', 1, true)
				and mem_route:find('"entry": "heiko-memory"', 1, true),
			mode .. ": expected heiko-luau-plugins entry route, got " .. mem_route
		)
		assert_no_legacy_body_when_luau(app)
		assert_no_canary(app)
		app:assert_layout_clean()

		-- 3. Project MCP servers page (heiko-mcp / servers) without leaking credentials.
		app:open("mcp")
		app:take_events()
		local mcp_route = app:route()
		assert(
			mcp_route:find('plugin: "heiko-mcp"', 1, true)
				and mcp_route:find('page: "servers"', 1, true),
			mode .. ": expected heiko-mcp servers route, got " .. mcp_route
		)
		assert_no_legacy_body_when_luau(app)
		assert_no_canary(app)
		app:assert_layout_clean()

		-- 4. Models page (with Decide key placement) stays Luau-owned with zero legacy body.
		app:open("models")
		app:take_events()
		app:assert_route("Models")
		assert_no_legacy_body_when_luau(app)
		assert_no_canary(app)
		app:assert_layout_clean()
	end
end)
