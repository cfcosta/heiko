--!strict

local heiko = require("@heiko")
local builtin_plugins = require("./builtin-plugins")
local layout = require("./layout")

builtin_plugins.register()

return heiko.ui.contributions({
	heiko.ui.root({
		id = "window",
		render = layout.render,
	}),
})
