return {
	tasks = {
		version = 1,
		scope = "project",
		row = { title = "string", done = "boolean" },
		queries = { list = { returns = "rows", limit = 50 } },
		commands = { finish = { target = "row", returns = "row" } },
	},
}
