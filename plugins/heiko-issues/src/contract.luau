return {
	issues = {
		version = 1,
		scope = "owner",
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
	issue_edit = {
		version = 1,
		scope = "owner",
		row = { title = "string", description = "string" },
		queries = {
			read = { limit = 1, returns = { record = { edit = "edit" } } },
		},
		commands = {
			edit = {
				target = "row",
				returns = "row",
				handler = "transaction",
				row_revision = "owner",
				offline = "queue",
				arguments = { title = "string", description = "string" },
			},
		},
	},
}
