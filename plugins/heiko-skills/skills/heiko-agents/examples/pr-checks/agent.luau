local heiko = require("heiko")

return heiko.agent({
	triggers = {
		inbox = { message = true },
		checks = require("pr-checks"),
	},
})
