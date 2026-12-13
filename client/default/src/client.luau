local heiko = require("heiko")
local layout = require("layout")
local composer = require("composer")

return heiko.ui.contributions({
	heiko.ui.root({
		id = "window",
		render = layout.render,
	}),
	composer.contribution,
})
