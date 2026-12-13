--!strict
local t = require("heiko").test
local tasks = t.service("tasks")

t.screen("finish one checklist record", function(app)
    local page = t.mount(app, {
        project = "sample",
        records = { [tasks] = {
            { id = "mail", title = "Mail", done = false, revision = "r1" },
            { id = "invoice", title = "Invoice", done = false, revision = "r2" },
        } },
        commands = { [tasks] = { finish = { done = true } } },
    })
    local request = page:press(tasks.finish, "invoice")
    t.equal(request.record, "invoice")
    t.equal(request.expected, "r2")
    t.equal(page:deliver(request).status, "ok")
    t.equal(page:stats().operations, 1)
    t.equal(page:stats().writes, 1)
    t.equal(assert(page:record(tasks, "mail")).done, false)
    t.equal(assert(page:record(tasks, "invoice")).done, true)
    app:assert_text("Completed Invoice")
end)
