--!strict

local heiko = require("@heiko")
local builtin_plugins = require("./builtin-plugins")
local registry = require("./ui-registry")

local function render_matching_route(
	routes: { (heiko.Window, any) -> heiko.Piece? },
	window: heiko.Window,
	ctx: { navigation: heiko.Navigation, children: heiko.RootChildren }
): heiko.Piece?
	for _, route in routes do
		local piece = route(window, ctx)
		if piece ~= nil then
			return piece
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
	local state: any = window.state
	local ctx = { navigation = navigation, children = children }

	local before_work = render_matching_route(builtin_plugins.before_work, window, ctx)
	if before_work ~= nil then
		return before_work
	end
	if state and state.active_work then
		return require("./active-work").render(state.active_work, window, navigation)
	end
	if state and state.history then
		return require("./history").render(state.history, window, navigation)
	end
	local after_work = render_matching_route(builtin_plugins.after_work, window, ctx)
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
		local run_body = if state.transcript_page and state.run_chrome.kind == "ready"
			then require("./transcript-page").render(state.transcript_page, window, navigation, children)
			else heiko.ui.text("This run is unavailable.")
		if state.run_chrome.kind == "ready" then
			local steer_ui = require("./run-steer").render(state.run_chrome)
			if steer_ui ~= nil then
				run_body = heiko.ui.with_footer(run_body, steer_ui)
			end
		end
		local insp = state.inspector
		local details_toggle = if insp and state.phone_navigation == nil
			then require("./inspector").render_toggle(insp)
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
	return heiko.ui.text("This page is unavailable.")
end

function layout.render(window: heiko.Window, navigation: heiko.Navigation, _body: heiko.Piece, children: heiko.RootChildren): heiko.Piece | heiko.WindowLayout
	local state: any = window.state
	if state and state.pair_flow then
		return require("./pair-flow").render(state.pair_flow, navigation, children)
	end
	if state and state.setup then
		return require("./setup").render(window, state.setup, navigation, children)
	end
	local content = apply_window_slots(
		main(window, navigation, children),
		window,
		{ navigation = navigation, children = children }
	)
	if state and state.agent_team then
        content = require("./agent-team").wrap(state.agent_team, content, window, children)
    end
    local overlays: { heiko.Overlay } = {}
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
			require("./sidebar").render(sidebar_data, window.virtual_lists["desktop-sidebar"], navigation, children, window),
			content
		)
	elseif phone_nav_data and phone_drawer_data then
		local drawer: heiko.Overlay
		content, drawer = require("./phone-navigation").render(window, navigation, content, inspector_drawer_id)
		table.insert(overlays, drawer)
	end
	local search = if state and state.search then require("./search-palette").render(state.search, navigation) else nil
	if #overlays > 0 or search then
		return heiko.ui.window(content, overlays, search)
	end
	return content
end

return table.freeze(layout)
