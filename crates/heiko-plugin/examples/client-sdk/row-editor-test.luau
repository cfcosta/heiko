--!strict
local t = require("heiko").test
local tasks = t.service("tasks")

t.screen("a checklist supplies public editor inputs", function(app)
    local page = t.mount(app, {
        project = "sample",
        records = { [tasks] = {
            { id = "mail", title = "Mail", done = false, note = "Bring a stamp", revision = "r1" },
        } },
        commands = { [tasks] = { finish = { done = true } } },
    })
    t.equal(assert(page:record(tasks, "mail")).note, "Bring a stamp")
    app:assert_text("Mail")
end)
