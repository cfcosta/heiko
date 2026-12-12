return {
	issues = {
		version = 1,
		scope = "project",
		row = { type = "string", title = "string", column = "string" },
		queries = {
			graph = {
				limit = 100,
				returns = {
					graph = {
						links = { limit = 32, kinds = { "blocks", "parent", "found_while", "related" } },
					},
				},
			},
		},
	},
}
