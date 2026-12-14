-- Ported MCP status, tool cards, and contributed Inbox rows (issue #373).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.has_text, ui.assert_default_root

local empty = json.decode("[]")
local SECRET_CANARY = "mcp-ui-env-secret-canary-77301"
local HEADER_CANARY = "tok-ui-header-canary-66209"

local function mcp_acts(events)
	local out = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.PluginAct ~= nil and ev.PluginAct.plugin == "heiko-mcp" then
			table.insert(out, ev.PluginAct.action)
		end
	end
	return out
end

local function assert_no_secrets(app)
	local encoded = json.encode(app:elements())
	t.equal(encoded:find(SECRET_CANARY, 1, true), nil, "env/credential canary must never appear in UI elements")
	t.equal(encoded:find(HEADER_CANARY, 1, true), nil, "header canary must never appear in UI elements")
end

local function make_catalog(servers, pending)
	return {
		Catalog = {
			agent = "coder",
			plugins = empty,
			projects = {
				{
					id = "proj-a",
					name = "Alpha Project",
					repos = empty,
					hidden = false,
					plugins = {
						["heiko-mcp"] = {
							started = true,
							servers = servers,
							pending = pending,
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
			plugin_settings = {},
			models = {
				options = empty,
				settings = { hidden = empty },
				agents = empty,
				access = { label = "", signed_in = false },
			},
		},
	}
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

local function make_pending(name, hash)
	return {
		name = name,
		repo = "app",
		transport = "npx -y @example/docs --token=" .. SECRET_CANARY,
		entry = {
			command = "npx",
			args = { "-y", "@example/docs" },
			env = { DOCS_TOKEN = SECRET_CANARY },
			headers = { Authorization = "Bearer " .. HEADER_CANARY },
		},
		hash = hash,
		later = false,
	}
end

local function make_live_run(id, project)
	return {
		Run = {
			id = id,
			project = project,
			title = "MCP tool run",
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
			children = empty,
			origin = "Root",
			started = "just now",
			log = empty,
			cost_before = 0,
			heads = {},
		},
	}
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_mcp_contributions_" .. mode .. "_tools_status_inbox_and_servers_deep_link",
		function(app)
			app[mode](app)
			app:open("client-inbox")
			require_client_root(app)
			app:take_events()

			local servers = {
				make_server("alpha", "connected", "mcp__alpha__search", "search", { readOnlyHint = true }),
				make_server("beta", "failed", "mcp__beta__search", "search", { destructiveHint = true }),
			}
			local pending = { make_pending("docs", "hash-docs-1") }

			app:host_update(make_catalog(servers, pending))
			app:host_update(make_live_run("run-mcp-1", "proj-a"))
			assert_no_secrets(app)
			app:assert_layout_clean()

			-- Contributed Inbox approval row: Approve & Not now emit exact heiko-mcp Acts.
			if find_button(app, "Approve") ~= nil then
				click_button(app, "Approve")
				local acts = mcp_acts(app:take_events())
				t.equal(#acts, 1, "Approve emits exactly one heiko-mcp PluginAct")
				t.equal(acts[1].act, "approve")
				t.equal(acts[1].project, "proj-a")
				t.equal(acts[1].server, "docs")
				t.equal(acts[1].hash, "hash-docs-1")
			end

			if find_button(app, "Not now") ~= nil then
				click_button(app, "Not now")
				local acts = mcp_acts(app:take_events())
				t.equal(#acts, 1, "Not now emits exactly one heiko-mcp PluginAct")
				t.equal(acts[1].act, "later")
				t.equal(acts[1].project, "proj-a")
				t.equal(acts[1].server, "docs")
				t.equal(acts[1].hash, "hash-docs-1")
			end

			-- Open run with two same-named tools (`search`) on different servers (`alpha` structured JSON, `beta` error).
			if mode == "phone" then
				click_button(app, "Runs")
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
			app:assert_text("heiko-mcp")
			app:assert_layout_clean()

			-- Servers deep link navigates cleanly to heiko-mcp / servers for proj-a.
			if find_button(app, "MCP servers") ~= nil then
				click_button(app, "MCP servers")
				local route = app:route()
				assert(route:find('plugin: "heiko-mcp"', 1, true), "exact heiko-mcp plugin route: " .. route)
				assert(route:find('page: "servers"', 1, true), "exact servers page route: " .. route)
				assert(route:find('"project": "proj-a"', 1, true), "exact project param: " .. route)
			end
		end
	)
end

t.screen(
	"client_mcp_contributions_withdrawn_server_late_response_no_transfer_and_no_secret_leak",
	function(app)
		app:desktop()
		app:open("client-inbox")
		require_client_root(app)
		app:take_events()

		app:host_update(make_catalog(
			{ make_server("alpha", "connected", "mcp__alpha__search", "search", { readOnlyHint = true }) },
			empty
		))
		app:host_update(make_live_run("run-withdraw", "proj-a"))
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
			{ make_server("gamma", "connected", "mcp__gamma__search", "search", { readOnlyHint = true }) },
			empty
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
