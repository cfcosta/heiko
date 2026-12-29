local heiko = require("heiko")

return heiko.agent({
	triggers = {
		inbox = { message = true },
		build = require("build-checks"),
	},
})
