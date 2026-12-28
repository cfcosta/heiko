--!strict

local heiko = require("@heiko")
local layout = require("./layout")

return heiko.ui.contributions({
	heiko.ui.root({
		id = "window",
		render = layout.render,
	}),
})
