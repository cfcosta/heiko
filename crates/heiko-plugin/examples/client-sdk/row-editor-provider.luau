--!strict
local heiko = require("heiko")

return heiko.plugin {
    uses = { store = true },
    services = {
        tasks = {
            records = { prefix = "task/" },
            queries = { list = heiko.records.list },
            commands = {
                finish = function(_task, args)
                    return { done = true, note = args.note }
                end,
            },
        },
    },
}
