return {
    tasks = {
        version = 1,
        scope = "owner",
        row = { title = "string", note = "string", done = "boolean" },
        queries = { list = { returns = "rows", limit = 20 } },
        commands = { finish = { target = "row", returns = "row", arguments = { note = "string" } } },
    },
}
