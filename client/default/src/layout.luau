local heiko = require("heiko")
local issues_graph = require("issues_graph")
local agent_form = require("new-agent-form")
local issue_form = require("issue-edit-form")
local mcp_summary = require("mcp-summary")
local sidebar = require("sidebar")
local project_picker = require("project-picker")

local layout = {}

local function main(window: heiko.Window, navigation: heiko.Navigation, body: heiko.Piece): heiko.Piece
	local mcp = window.mcp_summary
	if mcp then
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
		return mcp_summary.render(mcp, window.virtual_lists.mcp, management)
	end
	if window.agent_form then
		return agent_form.render(window.agent_form, {
			cancel = function() return navigation.agent_form({ kind = "cancel" }) end,
			start = function() return navigation.agent_form({ kind = "start" }) end,
			select = navigation.agent_form,
		})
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
	return { piece = "stack", key = "heiko-window", children = { body } }
end

function layout.render(window: heiko.Window, navigation: heiko.Navigation, body: heiko.Piece, children: heiko.RootChildren): heiko.Piece | heiko.WindowLayout
	local content = main(window, navigation, body)
	local name_field = children["native/project-create-name"]
	local picker: heiko.Piece? = nil
	local overlay: heiko.Overlay? = nil
	if name_field and window.project_picker then
		picker, overlay = project_picker.render(window, navigation, name_field)
	end
	if window.sidebar then
		content = heiko.ui.split(sidebar.render(window.sidebar, window.virtual_lists["desktop-sidebar"], navigation, children, picker), content)
	elseif picker then
		content = heiko.ui.with_header(picker, content)
	end
	if overlay then
		return heiko.ui.window(content, {overlay})
	end
	return content
end

return table.freeze(layout)
