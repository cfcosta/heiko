local heiko = require("heiko")
local issues_graph = require("issues_graph")
local agent_form = require("new-agent-form")
local issue_form = require("issue-edit-form")

local layout = {}

function layout.render(window: heiko.Window, navigation: heiko.Navigation, body: heiko.Piece): heiko.Piece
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

return table.freeze(layout)
