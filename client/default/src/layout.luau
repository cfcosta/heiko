local heiko = require("heiko")

local layout = {}

local function main(window: heiko.Window, navigation: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local state = (window :: any).state
	if state and state.inbox_list then
		return require("inbox-list").render(state.inbox_list, window, navigation, children)
	end
	if state and state.repository_rows then
		return require("repository-rows").render(state.repository_rows, window, navigation, children)
	end
	if state and state.models_page then
		return require("models-page").render(state.models_page, window, navigation, children)
	end
	if state and state.plugin_directory then
		return require("plugin-directory").render(state.plugin_directory, window.virtual_lists["plugin-directory"], navigation, children["native/client-releases"], window, children)
	end
	if state and state.phone_list then
		return require("phone-lists").render(window, navigation)
	end
	local mcp = window.mcp_summary
	if mcp then
		if window.mcp_editor and window.mcp_editor.mode ~= nil then
			return require("mcp-editor").render(window.mcp_editor, navigation, children)
		end
		local route = window.navigation.route
		local management: heiko.Piece? = nil
		if mcp.can_manage and route.route == "plugin" then
			local address = route.address
			local params: {[string]: string} = {manage = "true"}
			for key, value in address.params do
				if key ~= "project" or value ~= "" then
					params[key] = value
				end
			end
			management = heiko.ui.button("Manage MCP servers", navigation.go({
				route = "plugin",
				address = {package = address.package, page = address.page, params = params},
			}), "manage-mcp")
		end
		local mcp_view = require("mcp-summary").render(mcp, window.virtual_lists.mcp, management)
		local extras: { heiko.Piece } = {}
		if window.mcp_editor then
			table.insert(extras, require("mcp-editor").render(window.mcp_editor, navigation, children))
		end
		if window.mcp_actions then
			local actions_view = require("mcp-actions").render(window.mcp_actions, navigation)
			if actions_view ~= nil then
				table.insert(extras, actions_view)
			end
		end
		if #extras > 0 then
			return heiko.ui.with_footer(mcp_view, heiko.ui.style(heiko.ui.stack(extras), { spacing = "small" }))
		end
		return mcp_view
	end
	if window.agent_form then
		return require("new-agent-form").render(window.agent_form, {
			cancel = function() return navigation.agent_form({ kind = "cancel" }) end,
			start = function() return navigation.agent_form({ kind = "start" }) end,
			select = navigation.agent_form,
		})
	end
	if state and state.beads_page then
		return require("beads-page").render(state.beads_page, window, navigation, children)
	end
	if state and state.issues_board then
		return require("issues-board").render(state.issues_board, window, navigation, children)
	end
	if state and state.workspace_rail then
		return require("workspace-rail").render(state.workspace_rail, window, navigation, children)
	end
	if state and state.review_status then
		return require("review-status").render(state.review_status, window, navigation, children)
	end
	if state and state.active_work then
		return require("active-work").render(state.active_work, window, navigation)
	end
	if state and state.history then
		return require("history").render(state.history, window, navigation)
	end
	if type(window.issues_graph) == "table" then
		return require("issues_graph").render(window.issues_graph, window.viewport.width, navigation)
	end
	if state and state.issue_detail then
		return require("issue-detail").render(state.issue_detail, window, navigation, children)
	end
	if state and state.compare_forks then
		return require("compare-forks").render(state.compare_forks, window, navigation, children)
	end
	if state and state.phones_management then
		return require("phones-management").render(state.phones_management, window, navigation, children)
	end
	if state and state.decide_settings and state.decide_settings.placement == "key_page" then
		return require("decide-settings").render(state.decide_settings, navigation, children)
	end
	if state and state.outputs_read then
		local read_view = require("outputs-read").render(state.outputs_read, window, navigation)
		if state.outputs_destination then
			local dest_view = require("outputs-destination").render(state.outputs_destination, window, navigation, children)
			return heiko.ui.with_footer(read_view, dest_view)
		end
		return read_view
	end
	if state and state.outputs_destination then
		return require("outputs-destination").render(state.outputs_destination, window, navigation, children)
	end
	if window.direnv_settings then
		return require("direnv-settings").render(window.direnv_settings, window, navigation, children)
	end
	if window.agent_wakes and window.agent_wakes.placement == "full_page" then
		return require("agent-wakes").render(window.agent_wakes, window, navigation)
	end
	if state and state.agent_keys and state.agent_keys.placement == "full_page" then
		return require("agent-keys").render(state.agent_keys, window, navigation, children)
	end
	if window.agents_overview then
		local notices_piece = if window.agents_notices ~= nil and #window.agents_notices.notices > 0
			then require("agents-notices").render(window.agents_notices, window, navigation, children)
			else nil
		return require("agents-overview").render(window.agents_overview, window, navigation, children, notices_piece)
	end
	if window.agent_settings then
		return require("agent-settings").render(window.agent_settings, window, navigation)
	end
	if window.plugin_details then
		return require("plugin-details").render(window.plugin_details, window, navigation, children)
	end
	if state and state.settings then
		return require("settings").render(window, children)
	end
	if state and state.new_run then
		return require("new-run").render(state.new_run, window, navigation, children)
	end
	if state and state.run_chrome then
		local run_body = if state.transcript_page and state.run_chrome.available
			then require("transcript-page").render(state.transcript_page, window, navigation, children)
			else heiko.ui.text("This run is unavailable.")
		if state.run_steer then
			local steer_ui = require("run-steer").render(state.run_steer, navigation)
			if steer_ui ~= nil then
				run_body = heiko.ui.with_footer(run_body, steer_ui)
			end
		end
		local insp = state.inspector
		local details_toggle = if insp and state.phone_navigation == nil
			then require("inspector").render_toggle(insp, navigation)
			else nil
		local run_view = require("run-header").render(state.run_chrome, window, navigation, run_body, children, details_toggle)
		if insp and insp.placement == "pane" and insp.open then
			return heiko.ui.split(require("inspector").render_panel(insp, window, navigation, children), run_view, 280, "right")
		end
		return run_view
	end
	return { piece = "stack", key = "heiko-window", children = {} }
end

local function sidebar_has_link(sidebar_view: heiko.Sidebar, label: string): boolean
	for _, entry in sidebar_view.rows do
		if entry.kind.kind == "link" and entry.label == label then
			return true
		end
	end
	return false
end

function layout.render(window: heiko.Window, navigation: heiko.Navigation, _body: heiko.Piece, children: heiko.RootChildren): heiko.Piece | heiko.WindowLayout
	local state = (window :: any).state
	if state and state.pair_flow then
		return require("pair-flow").render(state.pair_flow, navigation, children, window)
	end
	local adding = state and state.repository_add
	if adding and adding.clones then
		return require("repository-add").render_progress(adding, adding.clones, window, navigation)
	end
	if state and state.setup then
		return require("setup").render(window, state.setup, navigation, children)
	end
	local content = main(window, navigation, children)
	local name_field = children["native/project-create-name"]
	local picker: heiko.Piece? = nil
	local overlays: {heiko.Overlay} = {}
	if name_field and window.project_picker then
		local project_overlay: heiko.Overlay
		picker, project_overlay = require("project-picker").render(window, navigation, name_field, (state and state.phone_navigation) ~= nil)
		table.insert(overlays, project_overlay)
	end
	local insp = state and state.inspector
	local inspector_drawer_id: string? = nil
	if insp and insp.placement == "drawer" then
		local inspector = require("inspector")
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
		local mcp_entry: heiko.Piece? = nil
		if window.mcp_contributions ~= nil and window.mcp_contributions.sidebar ~= nil then
			if not sidebar_has_link(sidebar_data, window.mcp_contributions.sidebar.label) then
				mcp_entry = require("mcp-contributions").render_sidebar(window.mcp_contributions, navigation)
			end
		end
		content = heiko.ui.split(require("sidebar").render(sidebar_data, window.virtual_lists["desktop-sidebar"], navigation, children, picker, mcp_entry), content)
	elseif phone_nav_data and phone_drawer_data then
		local drawer: heiko.Overlay
		content, drawer = require("phone-navigation").render(window, navigation, content, picker, inspector_drawer_id)
		table.insert(overlays, drawer)
	elseif picker then
		content = heiko.ui.with_header(picker, content)
	end
	local search = if window.search then require("search-palette").render(window.search, navigation) else nil
	if #overlays > 0 or search then
		return heiko.ui.window(content, overlays, search)
	end
	return content
end

return table.freeze(layout)
