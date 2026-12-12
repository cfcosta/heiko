local issues_graph = require("issues_graph")

local layout = {}

function layout.render(window, navigation, body)
	if type(window.issues_graph) == "table" then
		return issues_graph.render(window.issues_graph, window.viewport.width, navigation)
	end
	return { piece = "stack", key = "heiko-window", children = { body } }
end

return table.freeze(layout)
