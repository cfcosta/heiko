local heiko = require("heiko")

return heiko.agent({
	triggers = {
		inbox = { message = true },
		triage = require("issue-watch"),
	},
})
