-- heiko-std is not a plugin heiko runs: its files are the parts of the
-- `heiko` module every plugin has (`heiko.text`, `heiko.count`,
-- `heiko.values`, `heiko.store`, `heiko.files`, `heiko.http`, `heiko.decide`,
-- `heiko.infer`, `heiko.now`, `heiko.now_ms`, `heiko.time`, `heiko.tests`),
-- which heiko installs itself. This entry is here so the package's tests run as any
-- package's do, with a store, files, HTTP, the decider and the model to reach.
local heiko = require("heiko")

return heiko.plugin({
	uses = {
		store = true,
		search = true,
		owner_stores = true,
		decide = true,
		infer = true,
		github = true,
		files = { "workspace", { "data/heiko-std", write = true } },
		network = { "example.com" },
	},
	settings = {
		schema = {
			type = "object",
			properties = {
				alpha = { type = "integer" },
				beta = { type = "string" },
			},
		},
		default = { alpha = 10, beta = "two" },
	},
	jobs = {
		list_owners = {
			every = 3600,
			run = function()
				return heiko.store.owners()
			end,
		},
	},
})
