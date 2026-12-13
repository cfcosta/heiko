--!strict
local t = require("heiko").test
local tasks = t.service("tasks")

t.screen("a checklist supplies public editor inputs", function(app)
    local page = t.mount(app, {
        project = "sample",
        records = { [tasks] = {
            { id = "mail", title = "Mail", done = false, note = "Bring a stamp", revision = "r1" },
            { id = "invoice", title = "Invoice", done = false, note = "Due Friday", revision = "r2" },
        } },
        commands = { [tasks] = { finish = { done = true } } },
    })
    local invoice = assert(page:record(tasks, "invoice"))
    t.equal(assert(page:record(tasks, "mail")).note, "Bring a stamp")
    app:assert_text("Mail")
    local found, reason = pcall(function()
        page:press(tasks.finish, "mail")
    end)
    t.equal(found, false)
    assert(string.find(tostring(reason), "no live control for this operation and record", 1, true) ~= nil)

    page:open_editor("finish", "mail")
    app:assert_text("Review Mail")
    t.equal(page:press_editor("finish", "mail", "review") == nil, true)
    app:assert_text("Finish Mail")
    t.equal(page:stats().operations, 0)
    t.equal(page:stats().writes, 0)

    local request = assert(page:press_editor("finish", "mail", "save"))
    t.equal(request.command, "finish")
    t.equal(request.record, "mail")
    t.equal(request.expected, "r1")
    app:assert_text("waiting")
    t.equal(page:stats().writes, 0)
    t.equal(page:deliver(request).status, "ok")
    app:assert_text("applied")
    t.equal(page:stats().writes, 1)
    local mail = assert(page:record(tasks, "mail"))
    t.equal(mail.done, true)
    t.equal(mail.note, "Bring a stamp")
    t.equal(page:record(tasks, "invoice"), invoice)
    t.equal(page:deliver(request).id, request.id)
    t.equal(page:stats().writes, 1)
    t.equal(page:record(tasks, "mail"), mail)
end)
