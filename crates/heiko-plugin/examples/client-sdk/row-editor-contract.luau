return {
    tasks = {
        version = 1,
        scope = "project",
        row = { title = "string", note = "string", done = "boolean" },
        queries = { list = { returns = "rows", limit = 20 } },
        commands = { finish = { target = "row", returns = "row", arguments = { note = "string" } } },
    },
}
