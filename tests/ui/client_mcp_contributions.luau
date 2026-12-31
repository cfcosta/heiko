-- Ported MCP status, tool cards, and contributed Inbox rows (issue #373).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local find_button, click_button, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.has_text, ui.assert_default_root

local SECRET_CANARY = "mcp-ui-env-secret-canary-77301"
local HEADER_CANARY = "tok-ui-header-canary-66209"

local function assert_no_secrets(app)
	local encoded = json.encode(app:elements())
	t.equal(encoded:find(SECRET_CANARY, 1, true), nil, "env/credential canary must never appear in UI elements")
	t.equal(encoded:find(HEADER_CANARY, 1, true), nil, "header canary must never appear in UI elements")
end

local function make_catalog(servers)
	return fixtures.catalog({
		owners = fixtures.owners({ { id = "agent-0199b283-f06a-722b-8c75-476700ee1000", name = "ceo" } }),
		plugin_data = {
			["heiko-mcp"] = { started = true, servers = servers },
		},
	})
end

local function make_server(name, state, tool_full, tool_short, annotations)
	return {
		name = name,
		defined = "settings",
		enabled = true,
		state = state,
		transport = "https://alice:" .. SECRET_CANARY .. "@mcp.example.invalid/" .. name .. "?api_key=" .. SECRET_CANARY,
		env = { API_KEY = SECRET_CANARY },
		headers = { Authorization = "Bearer " .. HEADER_CANARY },
		tools = {
			{
				name = tool_full,
				tool = tool_short,
				exposure = "direct",
				annotations = annotations,
			},
		},
	}
end

local function make_live_run(id, owner)
	return {
		Run = fixtures.run({
			id = id,
			owner = owner,
			title = "MCP tool run",
			model = "gpt-6-luna",
			status = "Running",
		}),
	}
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_mcp_contributions_" .. mode .. "_tools_status_inbox_and_servers_deep_link",
		function(app)
			app[mode](app)
			app:open("client-home")
			require_client_root(app)
			app:take_events()

			local servers = {
				make_server("alpha", "connected", "mcp__alpha__search", "search", { readOnlyHint = true }),
				make_server("beta", "failed", "mcp__beta__search", "search", { destructiveHint = true }),
			}
			app:host_update(make_catalog(servers))
			app:host_update(make_live_run("run-mcp-1", "agent-0199b283-f06a-722b-8c75-476700ee1000"))
			assert_no_secrets(app)
			app:assert_layout_clean()
			t.equal(find_button(app, "Approve"), nil)
			t.equal(find_button(app, "Not now"), nil)

			-- Open run with two same-named tools (`search`) on different servers (`alpha` structured JSON, `beta` error).
			if mode == "phone" then
				click_button(app, "Chats")
			end
			click_button(app, "MCP tool run")
			require_client_root(app)
			app:run_event({
				ToolStart = {
					run = "run-mcp-1",
					call_id = "call-alpha",
					tool = "mcp__alpha__search",
					args = { query = "rust", api_key = SECRET_CANARY },
				},
			})
			app:run_event({
				ToolEnd = {
					run = "run-mcp-1",
					call_id = "call-alpha",
					output = {
						content = { { type = "text", text = "2 results" } },
						details = {
							server = "alpha",
							tool = "search",
							annotations = { readOnlyHint = true },
							structuredContent = {
								hits = 2,
								env = { LEAK = SECRET_CANARY },
							},
						},
					},
					is_error = false,
				},
			})
			app:run_event({
				ToolStart = {
					run = "run-mcp-1",
					call_id = "call-beta",
					tool = "mcp__beta__search",
					args = { query = "prod" },
				},
			})
			app:run_event({
				ToolEnd = {
					run = "run-mcp-1",
					call_id = "call-beta",
					output = {
						content = { { type = "text", text = "permission denied Authorization: Bearer " .. HEADER_CANARY } },
						details = {
							server = "beta",
							tool = "search",
							annotations = { destructiveHint = true },
						},
					},
					is_error = true,
				},
			})

			assert_no_secrets(app)
			app:assert_text("alpha · search")
			app:assert_text("beta · search")
			t.equal(find_button(app, "1 MCP server failed") ~= nil, true, "a failed server shows in the header")
			app:assert_layout_clean()

			-- Servers deep link navigates cleanly to heiko-mcp / servers in Heiko settings.
			if find_button(app, "MCP servers") ~= nil then
				click_button(app, "MCP servers")
				local route = app:route()
				assert(route:find('plugin: "heiko-mcp"', 1, true), "exact heiko-mcp plugin route: " .. route)
				assert(route:find('page: "servers"', 1, true), "exact servers page route: " .. route)
				t.equal(route:find('"owner"', 1, true), nil, "MCP settings are shared")
			end
		end
	)
end

t.screen(
	"client_mcp_contributions_withdrawn_server_late_response_no_transfer_and_no_secret_leak",
	function(app)
		app:desktop()
		app:open("client-home")
		require_client_root(app)
		app:take_events()

		app:host_update(make_catalog(
			{ make_server("alpha", "connected", "mcp__alpha__search", "search", { readOnlyHint = true }) }
		))
		app:host_update(make_live_run("run-withdraw", "agent-0199b283-f06a-722b-8c75-476700ee1000"))
		click_button(app, "MCP tool run")

		app:run_event({
			ToolStart = {
				run = "run-withdraw",
				call_id = "call-0",
				tool = "mcp__alpha__search",
				args = { query = "initial" },
			},
		})

		-- Withdraw alpha and replace with gamma (same tool name `search`), then deliver late response for call-0.
		app:host_update(make_catalog(
			{ make_server("gamma", "connected", "mcp__gamma__search", "search", { readOnlyHint = true }) }
		))
		app:run_event({
			ToolEnd = {
				run = "run-withdraw",
				call_id = "call-0",
				output = {
					content = { { type = "text", text = "late response token=" .. SECRET_CANARY } },
					details = { server = "gamma", tool = "search" },
				},
				is_error = false,
			},
		})

		assert_no_secrets(app)
		app:assert_text("alpha · search")
		t.equal(has_text(app, "gamma · search"), false, "late response must never transfer withdrawn alpha card to gamma")
		app:assert_layout_clean()
	end
)
