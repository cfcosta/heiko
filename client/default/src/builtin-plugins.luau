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

-- Keep selection order and availability beside the renderer. A route
-- may still be open when its plugin disappears from the catalog.
type Match = (window: heiko.Window, ctx: any) -> heiko.Piece?
local before_work: { Match } = {}
local after_work: { Match } = {}

local function state_route(routes: { Match }, id: string, title: string, plugin: string?, key: string, placement: string?, draw: Draw)
	local function selected(window: heiko.Window): boolean
		local state: any = (window :: any).state
		local view = state and state[key]
		return view ~= nil and (placement == nil or view.placement == placement)
	end

	registry.register_route({
		id = id,
		title = title,
		plugin = plugin,
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			if selected(window) then
				local state: any = (window :: any).state
				return draw(state[key], window, ctx, state)
			end
			return nil
		end,
	})
	table.insert(routes, function(window: heiko.Window, ctx: any): heiko.Piece?
		if not selected(window) then
			return nil
		end
		local entry = registry.route(id, window)
		if entry == nil then
			return heiko.ui.text("This page is unavailable.")
		end
		return entry.render(window, ctx)
	end)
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
	state_route(before_work, "inbox-list", "Inbox", nil, "inbox_list", nil, page(function()
		return require("./inbox-list")
	end))

	state_route(before_work, "repository-rows", "Repositories", nil, "repository_rows", nil, page(function()
		return require("./repository-rows")
	end))

	state_route(before_work, "models-page", "Models and accounts", nil, "models_page", nil, page(function()
		return require("./models-page")
	end))

	state_route(before_work, "model-accounts", "Accounts", nil, "model_accounts", nil, function(view, window, ctx)
		return require("./models-page").render_accounts(view, window, ctx.navigation, ctx.children)
	end)

	state_route(before_work, "plugin-directory", "Plugins", nil, "plugin_directory", nil, function(view, window, ctx)
		return require("./plugin-directory").render(
			view,
			window.virtual_lists["plugin-directory"],
			ctx.navigation,
			ctx.children["native/client-releases"],
			window,
			ctx.children
		)
	end)

	state_route(before_work, "phone-lists", "Lists", nil, "phone_list", nil, function(_view, window, ctx)
		return require("./phone-lists").render(window, ctx.navigation)
	end)

	state_route(before_work, "issues-board", "Issues", "heiko-issues", "issues_board", nil, page(function()
		return require("./issues-board")
	end))

	state_route(before_work, "review-status", "Review", nil, "review_status", nil, page(function()
		return require("./review-status")
	end))

	state_route(after_work, "issue-detail", "Issue", "heiko-issues", "issue_detail", nil, page(function()
		return require("./issue-detail")
	end))

	state_route(after_work, "phones-management", "Phones", "heiko-phones", "phones_management", nil, page(function()
		return require("./phones-management")
	end))

	state_route(after_work, "decide-settings", "TypeSafe", "heiko-decide", "decide_settings", "key_page", function(view, _window, ctx)
		return require("./decide-settings").render(view, ctx.navigation, ctx.children)
	end)

	state_route(after_work, "outputs-read", "Outputs", "heiko-outputs", "outputs_read", nil, function(view, window, ctx, state)
		local read_view = require("./outputs-read").render(view, window, ctx.navigation)
		if state.outputs_destination ~= nil then
			local dest_view =
				require("./outputs-destination").render(state.outputs_destination, window, ctx.navigation, ctx.children)
			return heiko.ui.with_footer(read_view, dest_view)
		end
		return read_view
	end)

	state_route(after_work, "outputs-destination", "Output destinations", "heiko-outputs", "outputs_destination", nil, page(function()
		return require("./outputs-destination")
	end))

	state_route(after_work, "mcp-editor", "MCP servers", "heiko-mcp", "mcp_editor", nil, page(function()
		return require("./mcp-editor")
	end))

	state_route(after_work, "direnv-settings", "direnv", "heiko-direnv", "direnv_settings", nil, page(function()
		return require("./direnv-settings")
	end))

	state_route(after_work, "agent-wakes", "Agent wakes", "heiko-agents", "agent_wakes", "full_page", function(view, window, ctx)
		return require("./agent-wakes").render(view, window, ctx.navigation)
	end)

	state_route(after_work, "agent-keys", "Agent keys", "heiko-agents", "agent_keys", "full_page", page(function()
		return require("./agent-keys")
	end))

	state_route(after_work, "agents-overview", "Agents", "heiko-agents", "agents_overview", nil, function(view, window, ctx, state)
		local notices_piece = if state.agents_notices ~= nil and #state.agents_notices.notices > 0
			then require("./agents-notices").render(state.agents_notices, window, ctx.navigation, ctx.children)
			else nil
		return require("./agents-overview").render(view, window, ctx.navigation, ctx.children, notices_piece)
	end)

	state_route(after_work, "agent-settings", "Agent settings", "heiko-agents", "agent_settings", nil, page(function()
		return require("./agent-settings")
	end))

	state_route(after_work, "plugin-details", "Plugin details", nil, "plugin_details", nil, page(function()
		return require("./plugin-details")
	end))
end

local draw_chatgpt_account = page(function()
	return require("./chatgpt-account")
end)

local draw_google_account = page(function()
	return require("./google-account")
end)

local draw_openrouter_account = page(function()
	return require("./openrouter-account")
end)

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

register_routes()
register_model_account_slots()
register_setup_provider_slots()
register_inspector_slots()
register_sidebar_slots()

return table.freeze({
	before_work = before_work,
	after_work = after_work,
})
