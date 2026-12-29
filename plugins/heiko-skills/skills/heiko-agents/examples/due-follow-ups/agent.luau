local heiko = require("heiko")

return heiko.agent({
	triggers = {
		inbox = { message = true },
		followup = require("follow-up-reminder"),
	},
})
