local heiko = require("heiko")
local issues_graph = require("issues_graph")
local issues_board = require("issues-board")
local beads_page = require("beads-page")
local issue_detail = require("issue-detail")
local plan_screen = require("plan-screen")
local agent_form = require("new-agent-form")
local issue_form = require("issue-edit-form")
local mcp_summary = require("mcp-summary")
local mcp_editor = require("mcp-editor")
local mcp_actions = require("mcp-actions")
local mcp_contributions = require("mcp-contributions")
local agents_overview = require("agents-overview")
local agents_notices = require("agents-notices")
local agent_wakes = require("agent-wakes")
local agent_keys = require("agent-keys")
local agent_settings = require("agent-settings")
local plugin_details = require("plugin-details")
local sidebar = require("sidebar")
local project_picker = require("project-picker")
local phone_navigation = require("phone-navigation")
local phone_lists = require("phone-lists")
local search_palette = require("search-palette")
local plugin_directory = require("plugin-directory")
local setup = require("setup")
local models_page = require("models-page")
local inbox_list = require("inbox-list")
local repository_rows = require("repository-rows")
local repository_add = require("repository-add")
local pair_flow = require("pair-flow")
local run_header = require("run-header")
local transcript_page = require("transcript-page")
local inspector = require("inspector")
local workspace_rail = require("workspace-rail")
local review_status = require("review-status")
local active_work = require("active-work")
local history = require("history")
local compare_forks = require("compare-forks")
local phones_management = require("phones-management")
local decide_settings = require("decide-settings")
local new_run = require("new-run")
local run_steer = require("run-steer")
local outputs_read = require("outputs-read")
local outputs_destination = require("outputs-destination")
local direnv_settings = require("direnv-settings")

local layout = {}

local function main(window: heiko.Window, navigation: heiko.Navigation, body: heiko.Piece, children: heiko.RootChildren): heiko.Piece
	if window.inbox then
		return inbox_list.render(window.inbox, window, navigation, children)
	end
	if window.repository_rows then
		return repository_rows.render(window.repository_rows, window, navigation, children)
	end
	if window.models_page then
		return models_page.render(window.models_page, window, navigation, children)
	end
	if window.plugin_directory then
		return plugin_directory.render(window.plugin_directory, window.virtual_lists["plugin-directory"], navigation, children["native/client-releases"])
	end
	if window.phone_list then
		return phone_lists.render(window, navigation)
	end
	local mcp = window.mcp_summary
	if mcp then
		if window.mcp_editor and window.mcp_editor.mode ~= nil then
			return mcp_editor.render(window.mcp_editor, navigation, children)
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
		local mcp_view = mcp_summary.render(mcp, window.virtual_lists.mcp, management)
		local extras: { heiko.Piece } = {}
		if window.mcp_editor then
			table.insert(extras, mcp_editor.render(window.mcp_editor, navigation, children))
		end
		if window.mcp_actions then
			local actions_view = mcp_actions.render(window.mcp_actions, navigation)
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
		return agent_form.render(window.agent_form, {
			cancel = function() return navigation.agent_form({ kind = "cancel" }) end,
			start = function() return navigation.agent_form({ kind = "start" }) end,
			select = navigation.agent_form,
		})
	end
	if window.beads_page then
		return beads_page.render(window.beads_page, window, navigation, children)
	end
	if window.issues_board then
		return issues_board.render(window.issues_board, window, navigation, children)
	end
	if window.workspace_rail then
		return workspace_rail.render(window.workspace_rail, window, navigation, children)
	end
	if window.review_status then
		return review_status.render(window.review_status, window, navigation, children)
	end
	if window.active_work then
		return active_work.render(window.active_work, window, navigation)
	end
	if window.history then
		return history.render(window.history, window, navigation)
	end
	if type(window.issues_graph) == "table" then
		return issues_graph.render(window.issues_graph, window.viewport.width, navigation)
	end
	if window.issue_form then
		return issue_form.render(window.issue_form, {
			choose = function(session) return navigation.issue_form({ kind = "choose_draft", session = session }) end,
			save = function() return navigation.issue_form({ kind = "save" }) end,
			cancel = function() return navigation.issue_form({ kind = "cancel" }) end,
		})
	end
	if window.issue_detail then
		return issue_detail.render(window.issue_detail, window, navigation, children)
	end
	if window.plan_screen then
		return plan_screen.render(window.plan_screen, window, navigation, children)
	end
	if window.compare_forks then
		return compare_forks.render(window.compare_forks, window, navigation, children)
	end
	if window.phones_management then
		return phones_management.render(window.phones_management, window, navigation, children)
	end
	if window.decide_settings and window.decide_settings.placement == "key_page" then
		return decide_settings.render(window.decide_settings, navigation, children)
	end
	if window.outputs_read then
		local read_view = outputs_read.render(window.outputs_read, window, navigation)
		if window.outputs_destination then
			local dest_view = outputs_destination.render(window.outputs_destination, window, navigation, children)
			return heiko.ui.with_footer(read_view, dest_view)
		end
		return read_view
	end
	if window.outputs_destination then
		return outputs_destination.render(window.outputs_destination, window, navigation, children)
	end
	if window.direnv_settings then
		return direnv_settings.render(window.direnv_settings, window, navigation, children)
	end
	if window.agent_wakes and window.agent_wakes.placement == "full_page" then
		return agent_wakes.render(window.agent_wakes, window, navigation)
	end
	if window.agent_keys and window.agent_keys.placement == "full_page" then
		return agent_keys.render(window.agent_keys, window, navigation, children)
	end
	if window.agents_overview then
		local notices_piece = if window.agents_notices ~= nil and #window.agents_notices.notices > 0
			then agents_notices.render(window.agents_notices, window, navigation, children)
			else nil
		return agents_overview.render(window.agents_overview, window, navigation, children, notices_piece)
	end
	if window.agent_settings then
		return agent_settings.render(window.agent_settings, window, navigation)
	end
	if window.plugin_details then
		return plugin_details.render(window.plugin_details, window, navigation, children)
	end
	if window.settings then
		local settings = window.settings
		local slot = settings.slot
		local content = if slot then children[slot] else nil
		content = content or heiko.ui.text(settings.message or "This settings page is unavailable.")
		if settings.framed then
			return heiko.ui.with_header(heiko.ui.style(heiko.ui.text(settings.title), {text = "heading"}), content)
		end
		return content
	end
	if window.new_run then
		return new_run.render(window.new_run, window, navigation, children)
	end
	if window.run_chrome then
		local run_body = if window.transcript_page and window.run_chrome.available
			then transcript_page.render(window.transcript_page, window, navigation, children)
			else heiko.ui.text("This run is unavailable.")
		if window.run_steer then
			local steer_ui = run_steer.render(window.run_steer, navigation)
			if steer_ui ~= nil then
				run_body = heiko.ui.with_footer(run_body, steer_ui)
			end
		end
		local insp = window.inspector
		local details_toggle = if insp and window.phone_navigation == nil
			then inspector.render_toggle(insp, navigation)
			else nil
		local run_view = run_header.render(window.run_chrome, window, navigation, run_body, children, details_toggle)
		if insp and insp.placement == "pane" and insp.open then
			return heiko.ui.split(inspector.render_panel(insp, window, navigation, children), run_view, 280)
		end
		return run_view
	end
	return { piece = "stack", key = "heiko-window", children = { body } }
end

local function sidebar_has_link(sidebar_view: heiko.Sidebar, label: string): boolean
	for _, entry in sidebar_view.rows do
		if entry.kind.kind == "link" and entry.label == label then
			return true
		end
	end
	return false
end

function layout.render(window: heiko.Window, navigation: heiko.Navigation, body: heiko.Piece, children: heiko.RootChildren): heiko.Piece | heiko.WindowLayout
	if window.pair_flow then
		return pair_flow.render(window.pair_flow, navigation, children)
	end
	local adding = window.repository_add
	if adding and adding.clones then
		return repository_add.render_progress(adding, adding.clones, window, navigation)
	end
	if window.setup then
		return setup.render(window, window.setup, navigation, children)
	end
	local content = main(window, navigation, body, children)
	local name_field = children["native/project-create-name"]
	local picker: heiko.Piece? = nil
	local overlays: {heiko.Overlay} = {}
	if name_field and window.project_picker then
		local project_overlay: heiko.Overlay
		picker, project_overlay = project_picker.render(window, navigation, name_field, window.phone_navigation ~= nil)
		table.insert(overlays, project_overlay)
	end
	local insp = window.inspector
	local inspector_drawer_id: string? = nil
	if insp and insp.placement == "drawer" then
		local anchor = if window.phone_navigation then "phone-details" else "inspector-toggle"
		table.insert(overlays, inspector.render_drawer(insp, window, navigation, children, anchor))
		if window.phone_navigation then
			inspector_drawer_id = inspector.DRAWER
		end
	end
	if window.sidebar then
		local mcp_entry: heiko.Piece? = nil
		if window.mcp_contributions ~= nil and window.mcp_contributions.sidebar ~= nil then
			if not sidebar_has_link(window.sidebar, window.mcp_contributions.sidebar.label) then
				mcp_entry = mcp_contributions.render_sidebar(window.mcp_contributions, navigation)
			end
		end
		content = heiko.ui.split(sidebar.render(window.sidebar, window.virtual_lists["desktop-sidebar"], navigation, children, picker, mcp_entry), content)
	elseif window.phone_navigation and window.phone_drawer then
		local drawer: heiko.Overlay
		content, drawer = phone_navigation.render(window, navigation, content, picker, inspector_drawer_id)
		table.insert(overlays, drawer)
	elseif picker then
		content = heiko.ui.with_header(picker, content)
	end
	local search = if window.search then search_palette.render(window.search, navigation) else nil
	if #overlays > 0 or search then
		return heiko.ui.window(content, overlays, search)
	end
	return content
end

return table.freeze(layout)
