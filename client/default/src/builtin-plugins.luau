--!strict

local heiko = require("heiko")
local registry = require("ui-registry")

local function sidebar_has_link(sidebar_view: heiko.Sidebar, label: string): boolean
	for _, entry in sidebar_view.rows do
		if entry.kind.kind == "link" and entry.label == label then
			return true
		end
	end
	return false
end

local function register_routes()
	registry.register_route({
		id = "inbox-list",
		title = "Inbox",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.inbox_list == nil then
				return nil
			end
			return require("inbox-list").render(state.inbox_list, window, ctx.navigation, ctx.children)
		end,
	})

	registry.register_route({
		id = "repository-rows",
		title = "Repositories",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.repository_rows == nil then
				return nil
			end
			return require("repository-rows").render(state.repository_rows, window, ctx.navigation, ctx.children)
		end,
	})

	registry.register_route({
		id = "models-page",
		title = "Models and accounts",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.models_page == nil then
				return nil
			end
			return require("models-page").render(state.models_page, window, ctx.navigation, ctx.children)
		end,
	})

	registry.register_route({
		id = "plugin-directory",
		title = "Plugins",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.plugin_directory == nil then
				return nil
			end
			return require("plugin-directory").render(
				state.plugin_directory,
				window.virtual_lists["plugin-directory"],
				ctx.navigation,
				ctx.children["native/client-releases"],
				window,
				ctx.children
			)
		end,
	})

	registry.register_route({
		id = "phone-lists",
		title = "Lists",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.phone_list == nil then
				return nil
			end
			return require("phone-lists").render(window, ctx.navigation)
		end,
	})

	registry.register_route({
		id = "mcp-summary",
		title = "MCP",
		plugin = "heiko-mcp",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local mcp = window.mcp_summary
			if mcp == nil then
				return nil
			end
			local state: any = (window :: any).state
			local navigation: heiko.Navigation = ctx.navigation
			local children: heiko.RootChildren = ctx.children
			if state ~= nil and state.mcp_editor ~= nil and state.mcp_editor.mode ~= nil then
				return require("mcp-editor").render(state.mcp_editor, navigation, children)
			end
			local route = window.navigation.route
			local management: heiko.Piece? = nil
			if mcp.can_manage and route.route == "plugin" then
				local address = route.address
				local params: { [string]: string } = { manage = "true" }
				for key, value in address.params do
					if key ~= "project" or value ~= "" then
						params[key] = value
					end
				end
				management = heiko.ui.button(
					"Manage MCP servers",
					navigation.go({
						route = "plugin",
						address = { package = address.package, page = address.page, params = params },
					}),
					"manage-mcp"
				)
			end
			local mcp_view = require("mcp-summary").render(mcp, window.virtual_lists.mcp, management)
			local extras: { heiko.Piece } = {}
			if state ~= nil and state.mcp_editor ~= nil then
				table.insert(extras, require("mcp-editor").render(state.mcp_editor, navigation, children))
			end
			if state ~= nil and state.mcp_actions ~= nil then
				local actions_view = require("mcp-actions").render(state.mcp_actions, navigation)
				if actions_view ~= nil then
					table.insert(extras, actions_view)
				end
			end
			if #extras > 0 then
				return heiko.ui.with_footer(mcp_view, heiko.ui.style(heiko.ui.stack(extras), { spacing = "small" }))
			end
			return mcp_view
		end,
	})

	registry.register_route({
		id = "new-agent-form",
		title = "New agent",
		plugin = "heiko-agents",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			if window.agent_form == nil then
				return nil
			end
			local navigation: heiko.Navigation = ctx.navigation
			return require("new-agent-form").render(window.agent_form, {
				cancel = function()
					return navigation.agent_form({ kind = "cancel" })
				end,
				start = function()
					return navigation.agent_form({ kind = "start" })
				end,
				select = navigation.agent_form,
			})
		end,
	})

	registry.register_route({
		id = "issues-board",
		title = "Issues",
		plugin = "heiko-issues",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.issues_board == nil then
				return nil
			end
			return require("issues-board").render(state.issues_board, window, ctx.navigation, ctx.children)
		end,
	})

	registry.register_route({
		id = "workspace-rail",
		title = "Workspace",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.workspace_rail == nil then
				return nil
			end
			return require("workspace-rail").render(state.workspace_rail, window, ctx.navigation, ctx.children)
		end,
	})

	registry.register_route({
		id = "review-status",
		title = "Review",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.review_status == nil then
				return nil
			end
			return require("review-status").render(state.review_status, window, ctx.navigation, ctx.children)
		end,
	})

	registry.register_route({
		id = "issues_graph",
		title = "Issues graph",
		plugin = "heiko-issues",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			if type(window.issues_graph) ~= "table" then
				return nil
			end
			return require("issues_graph").render(window.issues_graph, window.viewport.width, ctx.navigation)
		end,
	})

	registry.register_route({
		id = "issue-detail",
		title = "Issue",
		plugin = "heiko-issues",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.issue_detail == nil then
				return nil
			end
			return require("issue-detail").render(state.issue_detail, window, ctx.navigation, ctx.children)
		end,
	})

	registry.register_route({
		id = "compare-forks",
		title = "Compare forks",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.compare_forks == nil then
				return nil
			end
			return require("compare-forks").render(state.compare_forks, window, ctx.navigation, ctx.children)
		end,
	})

	registry.register_route({
		id = "phones-management",
		title = "Phones",
		plugin = "heiko-phones",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.phones_management == nil then
				return nil
			end
			return require("phones-management").render(state.phones_management, window, ctx.navigation, ctx.children)
		end,
	})

	registry.register_route({
		id = "decide-settings",
		title = "TypeSafe",
		plugin = "heiko-decide",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.decide_settings == nil or state.decide_settings.placement ~= "key_page" then
				return nil
			end
			return require("decide-settings").render(state.decide_settings, ctx.navigation, ctx.children)
		end,
	})

	registry.register_route({
		id = "outputs-read",
		title = "Outputs",
		plugin = "heiko-outputs",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.outputs_read == nil then
				return nil
			end
			local read_view = require("outputs-read").render(state.outputs_read, window, ctx.navigation)
			if state.outputs_destination ~= nil then
				local dest_view =
					require("outputs-destination").render(state.outputs_destination, window, ctx.navigation, ctx.children)
				return heiko.ui.with_footer(read_view, dest_view)
			end
			return read_view
		end,
	})

	registry.register_route({
		id = "outputs-destination",
		title = "Output destinations",
		plugin = "heiko-outputs",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.outputs_destination == nil then
				return nil
			end
			return require("outputs-destination").render(state.outputs_destination, window, ctx.navigation, ctx.children)
		end,
	})

	registry.register_route({
		id = "direnv-settings",
		title = "direnv",
		plugin = "heiko-direnv",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.direnv_settings == nil then
				return nil
			end
			return require("direnv-settings").render(state.direnv_settings, window, ctx.navigation, ctx.children)
		end,
	})

	registry.register_route({
		id = "agent-wakes",
		title = "Agent wakes",
		plugin = "heiko-agents",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.agent_wakes == nil or state.agent_wakes.placement ~= "full_page" then
				return nil
			end
			return require("agent-wakes").render(state.agent_wakes, window, ctx.navigation)
		end,
	})

	registry.register_route({
		id = "agent-keys",
		title = "Agent keys",
		plugin = "heiko-agents",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.agent_keys == nil or state.agent_keys.placement ~= "full_page" then
				return nil
			end
			return require("agent-keys").render(state.agent_keys, window, ctx.navigation, ctx.children)
		end,
	})

	registry.register_route({
		id = "agents-overview",
		title = "Agents",
		plugin = "heiko-agents",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.agents_overview == nil then
				return nil
			end
			local notices_piece = if state.agents_notices ~= nil and #state.agents_notices.notices > 0
				then require("agents-notices").render(state.agents_notices, window, ctx.navigation, ctx.children)
				else nil
			return require("agents-overview").render(
				state.agents_overview,
				window,
				ctx.navigation,
				ctx.children,
				notices_piece
			)
		end,
	})

	registry.register_route({
		id = "agent-settings",
		title = "Agent settings",
		plugin = "heiko-agents",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.agent_settings == nil then
				return nil
			end
			return require("agent-settings").render(state.agent_settings, window, ctx.navigation)
		end,
	})

	registry.register_route({
		id = "plugin-details",
		title = "Plugin details",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			if state == nil or state.plugin_details == nil then
				return nil
			end
			return require("plugin-details").render(state.plugin_details, window, ctx.navigation, ctx.children)
		end,
	})
end

local function register_model_account_slots()
	registry.register_slot("models.accounts", {
		id = "chatgpt-account",
		order = 10,
		plugin = "heiko-chatgpt",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			local chatgpt = if state and state.chatgpt_account then state.chatgpt_account else window.chatgpt_account
			if chatgpt and chatgpt.placement == "models" then
				return require("chatgpt-account").render(chatgpt, window, ctx.navigation, ctx.children)
			end
			return nil
		end,
	})

	registry.register_slot("models.accounts", {
		id = "openrouter-account",
		order = 20,
		plugin = "heiko-openrouter",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			local openrouter = if state and state.openrouter_account
				then state.openrouter_account
				else window.openrouter_account
			if openrouter and openrouter.placement == "models" then
				return require("openrouter-account").render(openrouter, ctx.navigation, ctx.children)
			end
			return nil
		end,
	})

	registry.register_slot("models.accounts", {
		id = "google-account",
		order = 30,
		plugin = "heiko-google",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			local google = if state and state.google_account then state.google_account else window.google_account
			if google and google.placement == "models" then
				return require("google-account").render(google, window, ctx.navigation, ctx.children)
			end
			return nil
		end,
	})

	registry.register_slot("models.accounts", {
		id = "decide-settings",
		order = 40,
		plugin = "heiko-decide",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			local decide = if state and state.decide_settings then state.decide_settings else window.decide_settings
			if decide and decide.placement == "models" then
				return require("decide-settings").render_card(decide, ctx.navigation, ctx.children)
			end
			return nil
		end,
	})
end

local function register_setup_provider_slots()
	registry.register_slot("setup.provider", {
		id = "openrouter-account",
		order = 10,
		plugin = "heiko-openrouter",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			local openrouter: any = (state and state.openrouter_account) or window.openrouter_account
			if openrouter and openrouter.placement == "setup" then
				return require("openrouter-account").render(openrouter, ctx.navigation, ctx.children)
			end
			return nil
		end,
	})

	registry.register_slot("setup.provider", {
		id = "google-account",
		order = 20,
		plugin = "heiko-google",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			local google: any = (state and state.google_account) or window.google_account
			if google and google.placement == "setup" then
				return require("google-account").render(google, window, ctx.navigation, ctx.children)
			end
			return nil
		end,
	})

	registry.register_slot("setup.provider", {
		id = "chatgpt-account",
		order = 30,
		plugin = "heiko-chatgpt",
		render = function(window: heiko.Window, ctx: any): heiko.Piece?
			local state: any = (window :: any).state
			local chatgpt: any = (state and state.chatgpt_account) or window.chatgpt_account
			if chatgpt and chatgpt.placement == "setup" then
				return require("chatgpt-account").render(chatgpt, window, ctx.navigation, ctx.children)
			end
			return nil
		end,
	})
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
				then require("agents-notices").render(state.agents_notices, window, nav, children)
				else nil
			local wakes_piece = if state.agent_wakes ~= nil and state.agent_wakes.placement == "inspector_preview"
				then require("agent-wakes").render(state.agent_wakes, window, nav)
				else nil
			local keys_view: any = (state and state.agent_keys) or window.agent_keys
			local keys_piece = if keys_view ~= nil and keys_view.placement == "inspector_preview"
				then require("agent-keys").render(keys_view, window, nav, children)
				else nil
			return require("agent-panel").render_inspector(state.agent_panel, window, nav, children, {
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
				return require("tool-artifacts").render_inspector(artifacts_view, ctx.navigation, ctx.children)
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
			return require("mcp-contributions").render_sidebar(state.mcp_contributions, ctx.navigation)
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
