local layout = {}

function layout.render(_window, _navigation, body)
	return { piece = "stack", key = "heiko-window", children = { body } }
end

return table.freeze(layout)
