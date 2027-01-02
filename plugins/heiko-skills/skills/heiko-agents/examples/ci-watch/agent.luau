local heiko = require("heiko")

return heiko.agent({
	triggers = {
		inbox = { message = true },
		ci = require("ci-watch"),
	},
})
