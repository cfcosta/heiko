--!strict

local heiko = require("@heiko")
local registry = require("./ui-registry")

local function sidebar_has_link(sidebar_view: heiko.Sidebar, label: string): boolean
	for _, entry in sidebar_view.rows do
		if entry.kind.kind == "link" and entry.label == label then
			return true
		end
	end
	return false
end

--- What draws a view of the window's state: the view, the window, what
--- the registry gives a `render`, and the whole state.
type Draw = (view: any, window: heiko.Window, ctx: any, state: any) -> heiko.Piece?

--- Draws a view the way most pages are drawn, with the module `load`
--- gives. The module is read when the page is first drawn.
local function page(load: () -> any): Draw
	return function(view: any, window: heiko.Window, ctx: any): heiko.Piece?
		return load().render(view, window, ctx.navigation, ctx.children)
	end
end

--- Registers the route `id`, which draws the window's `state[key]` with
--- `draw`: nothing when the state does not hold it, or holds it for
--- another placement than the one named.
local function state_route(id: string, title: string, plugin: string?, key: string, placement: string?, draw: Draw)
	registry.register_route({
		id = id,
		title = title,
		plugin = plugin,
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state[key] == nil then
				return nil
			end
			if placement ~= nil and state[key].placement ~= placement then
				return nil
			end
			return draw(state[key], window, ctx, state)
		end,
	})
end

--- Registers `id` in `slot`, which draws the view `key` of the window's
--- state, or else of the window, with `draw` when it is for `placement`.
local function placed_slot(
	slot: string,
	id: string,
	order: number,
	plugin: string,
	key: string,
	placement: string,
	draw: Draw
)
	registry.register_slot(slot, {
		id = id,
		order = order,
		plugin = plugin,
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			local view: any = (state and state[key]) or (window :: any)[key]
			if view and view.placement == placement then
				return draw(view, window, ctx, state)
			end
			return nil
		end,
	})
end

local function register_routes()
	state_route("inbox-list", "Inbox", nil, "inbox_list", nil, page(function()
		return require("./inbox-list")
	end))

	state_route("repository-rows", "Repositories", nil, "repository_rows", nil, page(function()
		return require("./repository-rows")
	end))

	state_route("models-page", "Models and accounts", nil, "models_page", nil, page(function()
		return require("./models-page")
	end))

	state_route("plugin-directory", "Plugins", nil, "plugin_directory", nil, function(view, window, ctx)
		return require("./plugin-directory").render(
			view,
			window.virtual_lists["plugin-directory"],
			ctx.navigation,
			ctx.children["native/client-releases"],
			window,
			ctx.children
		)
	end)

	state_route("phone-lists", "Lists", nil, "phone_list", nil, function(_view, window, ctx)
		return require("./phone-lists").render(window, ctx.navigation)
	end)

	registry.register_route({
		id = "mcp-summary",
		title = "MCP",
		plugin = "heiko-mcp",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			local mcp = if state ~= nil then state.mcp_summary else nil
			if mcp == nil then
				return nil
			end
			local navigation: heiko.Navigation = ctx.navigation
			local children: heiko.RootChildren = ctx.children
			local mcp_editor = if state ~= nil then state.mcp_editor else nil
			local mcp_actions = if state ~= nil then state.mcp_actions else nil
			if mcp_editor ~= nil and mcp_editor.mode ~= nil then
				return require("./mcp-editor").render(mcp_editor, navigation, children)
			end
			local route = state.route
			local management: heiko.Piece? = nil
			if mcp.can_manage and mcp_editor == nil and type(route) == "table" and route.route == "plugin" then
				local address = route.address
				local params: { [string]: string } = { manage = "true" }
				for key, value in address.params do
					if key ~= "project" or value ~= "" then
						params[key] = value
					end
				end
				management = heiko.ui.button(
					"Manage MCP servers",
					({
						kind = "navigate_route",
						route = {
							route = "plugin",
							address = { package = address.package, page = address.page, params = params },
						},
					} :: any),
					"manage-mcp"
				)
			end
			return require("./mcp-summary").render(
				mcp,
				window.virtual_lists.mcp,
				management,
				mcp_editor,
				mcp_actions,
				navigation,
				window.viewport.width,
				window
			)
		end,
	})

	registry.register_route({
		id = "new-agent-form",
		title = "New agent",
		plugin = "heiko-agents",
		render = function(window: heiko.Window, _ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			local form = if state ~= nil then state.agent_form else nil
			if form == nil then
				return nil
			end
			return require("./new-agent-form").render(form, {
				cancel = function()
					return ({ kind = "agent_form", action = { kind = "cancel" } } :: any)
				end,
				start = function()
					return ({ kind = "agent_form", action = { kind = "start" } } :: any)
				end,
				select = function(action: any)
					return ({ kind = "agent_form", action = action } :: any)
				end,
			})
		end,
	})

	state_route("issues-board", "Issues", "heiko-issues", "issues_board", nil, page(function()
		return require("./issues-board")
	end))

	state_route("workspace-rail", "Workspace", nil, "workspace_rail", nil, page(function()
		return require("./workspace-rail")
	end))

	state_route("review-status", "Review", nil, "review_status", nil, page(function()
		return require("./review-status")
	end))

	registry.register_route({
		id = "issues_graph",
		title = "Issues graph",
		plugin = "heiko-issues",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			local graph = if state ~= nil then state.issues_graph else nil
			if type(graph) ~= "table" then
				return nil
			end
			return require("./issues_graph").render(graph, window.viewport.width, ctx.navigation)
		end,
	})

	state_route("issue-detail", "Issue", "heiko-issues", "issue_detail", nil, page(function()
		return require("./issue-detail")
	end))

	state_route("compare-forks", "Compare forks", nil, "compare_forks", nil, page(function()
		return require("./compare-forks")
	end))

	state_route("phones-management", "Phones", "heiko-phones", "phones_management", nil, page(function()
		return require("./phones-management")
	end))

	state_route("decide-settings", "TypeSafe", "heiko-decide", "decide_settings", "key_page", function(view, _window, ctx)
		return require("./decide-settings").render(view, ctx.navigation, ctx.children)
	end)

	state_route("outputs-read", "Outputs", "heiko-outputs", "outputs_read", nil, function(view, window, ctx, state)
		local read_view = require("./outputs-read").render(view, window, ctx.navigation)
		if state.outputs_destination ~= nil then
			local dest_view =
				require("./outputs-destination").render(state.outputs_destination, window, ctx.navigation, ctx.children)
			return heiko.ui.with_footer(read_view, dest_view)
		end
		return read_view
	end)

	state_route("outputs-destination", "Output destinations", "heiko-outputs", "outputs_destination", nil, page(function()
		return require("./outputs-destination")
	end))

	state_route("direnv-settings", "direnv", "heiko-direnv", "direnv_settings", nil, page(function()
		return require("./direnv-settings")
	end))

	state_route("agent-wakes", "Agent wakes", "heiko-agents", "agent_wakes", "full_page", function(view, window, ctx)
		return require("./agent-wakes").render(view, window, ctx.navigation)
	end)

	state_route("agent-keys", "Agent keys", "heiko-agents", "agent_keys", "full_page", page(function()
		return require("./agent-keys")
	end))

	state_route("agents-overview", "Agents", "heiko-agents", "agents_overview", nil, function(view, window, ctx, state)
		local notices_piece = if state.agents_notices ~= nil and #state.agents_notices.notices > 0
			then require("./agents-notices").render(state.agents_notices, window, ctx.navigation, ctx.children)
			else nil
		return require("./agents-overview").render(view, window, ctx.navigation, ctx.children, notices_piece)
	end)

	state_route("agent-settings", "Agent settings", "heiko-agents", "agent_settings", nil, function(view, window, ctx)
		return require("./agent-settings").render(view, window, ctx.navigation)
	end)

	state_route("plugin-details", "Plugin details", nil, "plugin_details", nil, page(function()
		return require("./plugin-details")
	end))
end

local draw_chatgpt_account = page(function()
	return require("./chatgpt-account")
end)

local draw_google_account = page(function()
	return require("./google-account")
end)

local function draw_openrouter_account(view: any, _window: heiko.Window, ctx: any): heiko.Piece?
	return require("./openrouter-account").render(view, ctx.navigation, ctx.children)
end

local function draw_decide_card(view: any, _window: heiko.Window, ctx: any): heiko.Piece?
	return require("./decide-settings").render_card(view, ctx.navigation, ctx.children)
end

local function register_model_account_slots()
	local slot = "models.accounts"
	placed_slot(slot, "chatgpt-account", 10, "heiko-chatgpt", "chatgpt_account", "models", draw_chatgpt_account)
	placed_slot(slot, "openrouter-account", 20, "heiko-openrouter", "openrouter_account", "models", draw_openrouter_account)
	placed_slot(slot, "google-account", 30, "heiko-google", "google_account", "models", draw_google_account)
	placed_slot(slot, "decide-settings", 40, "heiko-decide", "decide_settings", "models", draw_decide_card)
end

local function register_setup_provider_slots()
	local slot = "setup.provider"
	placed_slot(slot, "openrouter-account", 10, "heiko-openrouter", "openrouter_account", "setup", draw_openrouter_account)
	placed_slot(slot, "google-account", 20, "heiko-google", "google_account", "setup", draw_google_account)
	placed_slot(slot, "chatgpt-account", 30, "heiko-chatgpt", "chatgpt_account", "setup", draw_chatgpt_account)
end

local function register_inspector_slots()
	registry.register_slot("inspector.details", {
		id = "agent-panel",
		order = 10,
		plugin = "heiko-agents",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.agent_panel == nil then
				return nil
			end
			local nav: heiko.Navigation = ctx.navigation
			local children: heiko.RootChildren = ctx.children
			local notices_piece = if state.agents_notices ~= nil and #state.agents_notices.notices > 0
				then require("./agents-notices").render(state.agents_notices, window, nav, children)
				else nil
			local wakes_piece = if state.agent_wakes ~= nil and state.agent_wakes.placement == "inspector_preview"
				then require("./agent-wakes").render(state.agent_wakes, window, nav)
				else nil
			local keys_view: any = (state and state.agent_keys) or window.agent_keys
			local keys_piece = if keys_view ~= nil and keys_view.placement == "inspector_preview"
				then require("./agent-keys").render(keys_view, window, nav, children)
				else nil
			return require("./agent-panel").render_inspector(state.agent_panel, window, nav, children, {
				notices = notices_piece,
				wakes = wakes_piece,
				keys = keys_piece,
			})
		end,
	})

	registry.register_slot("inspector.details", {
		id = "tool-artifacts",
		order = 20,
		plugin = "heiko-tools",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			local artifacts_view: any = (state and state.tool_artifacts) or window.tool_artifacts
			if artifacts_view ~= nil and (#artifacts_view.artifacts > 0 or artifacts_view.grant_error ~= nil) then
				return require("./tool-artifacts").render_inspector(artifacts_view, ctx.navigation, ctx.children)
			end
			return nil
		end,
	})
end

local function register_sidebar_slots()
	registry.register_slot("sidebar.entries", {
		id = "mcp-contributions",
		order = 10,
		plugin = "heiko-mcp",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.mcp_contributions == nil or state.mcp_contributions.sidebar == nil then
				return nil
			end
			if ctx.sidebar ~= nil and sidebar_has_link(ctx.sidebar, state.mcp_contributions.sidebar.label) then
				return nil
			end
			return require("./mcp-contributions").render_sidebar(state.mcp_contributions, ctx.navigation)
		end,
	})
end

local function register()
	register_routes()
	register_model_account_slots()
	register_setup_provider_slots()
	register_inspector_slots()
	register_sidebar_slots()
end

return table.freeze({
	register = register,
})
