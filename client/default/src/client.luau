local heiko = require("heiko")
local layout = require("layout")

return heiko.ui.root({
	id = "window",
	render = layout.render,
})
