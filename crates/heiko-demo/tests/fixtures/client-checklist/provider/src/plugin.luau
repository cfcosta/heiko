local h = require("heiko")
return h.plugin {
	uses = { store = true },
	services = {
		tasks = {
			records = { prefix = "test-record/" },
			queries = { list = h.records.list },
			commands = { finish = function(_task)
				return { done = true }
			end },
		},
	},
}
