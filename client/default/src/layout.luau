--!strict

local heiko = require("@heiko")
local builtin_plugins = require("./builtin-plugins")
local registry = require("./ui-registry")

builtin_plugins.register()

type RouteMatcher = {
	id: string,
	active: (window: heiko.Window, state: any) -> boolean,
}

local BEFORE_WORK_ROUTES: { RouteMatcher } = {
	{ id = "inbox-list", active = function(_, s) return s ~= nil and s.inbox_list ~= nil end },
	{ id = "repository-rows", active = function(_, s) return s ~= nil and s.repository_rows ~= nil end },
	{ id = "models-page", active = function(_, s) return s ~= nil and s.models_page ~= nil end },
	{ id = "plugin-directory", active = function(_, s) return s ~= nil and s.plugin_directory ~= nil end },
	{ id = "phone-lists", active = function(_, s) return s ~= nil and s.phone_list ~= nil end },
	{ id = "mcp-summary", active = function(_, s) return s ~= nil and s.mcp_summary ~= nil end },
	{ id = "new-agent-form", active = function(_, s) return s ~= nil and s.agent_form ~= nil end },
	{ id = "issues-board", active = function(_, s) return s ~= nil and s.issues_board ~= nil end },
	{ id = "workspace-rail", active = function(_, s) return s ~= nil and s.workspace_rail ~= nil end },
	{ id = "review-status", active = function(_, s) return s ~= nil and s.review_status ~= nil end },
}

local AFTER_WORK_ROUTES: { RouteMatcher } = {
	{ id = "issues_graph", active = function(_, s) return s ~= nil and type(s.issues_graph) == "table" end },
	{ id = "issue-detail", active = function(_, s) return s ~= nil and s.issue_detail ~= nil end },
	{ id = "compare-forks", active = function(_, s) return s ~= nil and s.compare_forks ~= nil end },
	{ id = "phones-management", active = function(_, s) return s ~= nil and s.phones_management ~= nil end },
	{
		id = "decide-settings",
		active = function(_, s)
			return s ~= nil and s.decide_settings ~= nil and s.decide_settings.placement == "key_page"
		end,
	},
	{ id = "outputs-read", active = function(_, s) return s ~= nil and s.outputs_read ~= nil end },
	{ id = "outputs-destination", active = function(_, s) return s ~= nil and s.outputs_destination ~= nil end },
	{ id = "direnv-settings", active = function(_, s) return s ~= nil and s.direnv_settings ~= nil end },
	{
		id = "agent-wakes",
		active = function(_, s)
			return s ~= nil and s.agent_wakes ~= nil and s.agent_wakes.placement == "full_page"
		end,
	},
	{
		id = "agent-keys",
		active = function(_, s)
			return s ~= nil and s.agent_keys ~= nil and s.agent_keys.placement == "full_page"
		end,
	},
	{ id = "agents-overview", active = function(_, s) return s ~= nil and s.agents_overview ~= nil end },
	{ id = "agent-settings", active = function(_, s) return s ~= nil and s.agent_settings ~= nil end },
	{ id = "plugin-details", active = function(_, s) return s ~= nil and s.plugin_details ~= nil end },
}

local function render_matching_route(
	matchers: { RouteMatcher },
	window: heiko.Window,
	state: any,
	ctx: { navigation: heiko.Navigation, children: heiko.RootChildren }
): heiko.Piece?
	for _, matcher in matchers do
		if matcher.active(window, state) then
			local entry = registry.route(matcher.id, window)
			if entry ~= nil then
				local piece = entry.render(window, ctx)
				if piece ~= nil then
					return piece
				end
			end
		end
	end
	return nil
end

local function render_plugin_route(
	window: heiko.Window,
	state: any,
	ctx: { navigation: heiko.Navigation, children: heiko.RootChildren }
): heiko.Piece?
	local nav_route: any = if state ~= nil then state.route else nil
	if type(nav_route) == "table" and nav_route.route == "plugin" and type(nav_route.address) == "table" then
		local addr = nav_route.address
		if type(addr.package) == "string" and type(addr.page) == "string" then
			local namespaced = registry.route(addr.package .. "/" .. addr.page, window)
			if namespaced ~= nil then
				local piece = namespaced.render(window, ctx)
				if piece ~= nil then
					return piece
				end
			end
			local bare = registry.route(addr.page, window)
			if bare ~= nil then
				local piece = bare.render(window, ctx)
				if piece ~= nil then
					return piece
				end
			end
		end
	end
	if state ~= nil and type(state.route) == "string" then
		local entry = registry.route(state.route, window)
		if entry ~= nil then
			local piece = entry.render(window, ctx)
			if piece ~= nil then
				return piece
			end
		end
	end
	return nil
end

local function apply_window_slots(
	content: heiko.Piece,
	window: heiko.Window,
	ctx: { navigation: heiko.Navigation, children: heiko.RootChildren }
): heiko.Piece
	local headers = registry.slot("window.header", window, ctx)
	if #headers == 1 then
		content = heiko.ui.with_header(headers[1], content)
	elseif #headers > 1 then
		content = heiko.ui.with_header(heiko.ui.style(heiko.ui.stack(headers), { spacing = "small" }), content)
	end
	local footers = registry.slot("window.footer", window, ctx)
	if #footers == 1 then
		content = heiko.ui.with_footer(content, footers[1])
	elseif #footers > 1 then
		content = heiko.ui.with_footer(content, heiko.ui.style(heiko.ui.stack(footers), { spacing = "small" }))
	end
	return content
end

local layout = {}

local function main(window: heiko.Window, navigation: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local state: any = (window :: any).state
	local ctx = { navigation = navigation, children = children }

	local before_work = render_matching_route(BEFORE_WORK_ROUTES, window, state, ctx)
	if before_work ~= nil then
		return before_work
	end
	if state and state.active_work then
		return require("./active-work").render(state.active_work, window, navigation)
	end
	if state and state.history then
		return require("./history").render(state.history, window, navigation)
	end
	local after_work = render_matching_route(AFTER_WORK_ROUTES, window, state, ctx)
	if after_work ~= nil then
		return after_work
	end
	if state and state.settings then
		return require("./settings").render(window, children, navigation)
	end
	if state and state.new_run then
		return require("./new-run").render(state.new_run, window, navigation, children)
	end
	if state and state.run_chrome then
		local run_body = if state.transcript_page and state.run_chrome.available
			then require("./transcript-page").render(state.transcript_page, window, navigation, children)
			else heiko.ui.text("This run is unavailable.")
		if state.run_steer then
			local steer_ui = require("./run-steer").render(state.run_steer, navigation)
			if steer_ui ~= nil then
				run_body = heiko.ui.with_footer(run_body, steer_ui)
			end
		end
		local insp = state.inspector
		local details_toggle = if insp and state.phone_navigation == nil
			then require("./inspector").render_toggle(insp, navigation)
			else nil
		local run_view = require("./run-header").render(state.run_chrome, window, navigation, run_body, children, details_toggle)
		if insp and insp.placement == "pane" and insp.open then
			return heiko.ui.split(require("./inspector").render_panel(insp, window, navigation, children), run_view, 280, "right")
		end
		return run_view
	end
	local plugin_route = render_plugin_route(window, state, ctx)
	if plugin_route ~= nil then
		return plugin_route
	end
	return { piece = "stack", key = "heiko-window", children = {} }
end

function layout.render(window: heiko.Window, navigation: heiko.Navigation, _body: heiko.Piece, children: heiko.RootChildren): heiko.Piece | heiko.WindowLayout
	local state: any = (window :: any).state
	if state and state.pair_flow then
		return require("./pair-flow").render(state.pair_flow, navigation, children, window)
	end
	local adding = state and state.repository_add
	if adding and adding.clones then
		return require("./repository-add").render_progress(adding, adding.clones, window, navigation)
	end
	if state and state.setup then
		return require("./setup").render(window, state.setup, navigation, children)
	end
	local content = apply_window_slots(
		main(window, navigation, children),
		window,
		{ navigation = navigation, children = children }
	)
	local name_field = children["native/project-create-name"]
	local picker: heiko.Piece? = nil
	local overlays: { heiko.Overlay } = {}
	if name_field and state and state.project_picker then
		local project_overlay: heiko.Overlay
		picker, project_overlay = require("./project-picker").render(window, navigation, name_field, (state and state.phone_navigation) ~= nil)
		table.insert(overlays, project_overlay)
	end
	local insp = state and state.inspector
	local inspector_drawer_id: string? = nil
	if insp and insp.placement == "drawer" then
		local inspector = require("./inspector")
		local anchor = if state and state.phone_navigation then "phone-details" else "inspector-toggle"
		table.insert(overlays, inspector.render_drawer(insp, window, navigation, children, anchor))
		if state and state.phone_navigation then
			inspector_drawer_id = inspector.DRAWER
		end
	end
	local sidebar_data = state and state.sidebar
	local phone_nav_data = state and state.phone_navigation
	local phone_drawer_data = state and state.phone_drawer
	if sidebar_data then
		content = heiko.ui.split(
			require("./sidebar").render(sidebar_data, window.virtual_lists["desktop-sidebar"], navigation, children, picker, window),
			content
		)
	elseif phone_nav_data and phone_drawer_data then
		local drawer: heiko.Overlay
		content, drawer = require("./phone-navigation").render(window, navigation, content, picker, inspector_drawer_id)
		table.insert(overlays, drawer)
	elseif picker then
		content = heiko.ui.with_header(picker, content)
	end
	local search = if state and state.search then require("./search-palette").render(state.search, navigation) else nil
	if #overlays > 0 or search then
		return heiko.ui.window(content, overlays, search)
	end
	return content
end

return table.freeze(layout)
