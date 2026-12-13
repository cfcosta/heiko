--!strict
local t = require("heiko").test
local gen = t.gen
local tasks = t.service("tasks")

t.screen_property("row editor routes local input and correlated delivery", function(draw, app)
    local width = draw(gen.sampled_from({390, 1440}))
    local after = draw(gen.sampled_from({390, 1440}))
    local reversed = draw(gen.booleans())
    local row = draw(gen.sampled_from({"mail", "invoice"}))
    local other = if row == "mail" then "invoice" else "mail"
    local editor = draw(gen.sampled_from({"finish", "archive"}))
    local another = if editor == "finish" then "archive" else "finish"
    local open_text = if editor == "finish" then "Review Twin" else "Archive Twin"
    local save_text = if editor == "finish" then "Finish Twin" else "Store Twin"
    local expected = if row == "mail" then "r1" else "r2"
    local outcome = draw(gen.sampled_from({"applied", "conflict", "denied", "detached"}))
    local data_first = draw(gen.booleans())
    app:resize(width, 844)
    local function mount(reverse: boolean)
        return t.mount(app, {
            project = "sample",
            reverse = reverse,
            records = { [tasks] = {
                { id = "mail", title = "Twin", done = false, note = "Mail note", revision = "r1" },
                { id = "invoice", title = "Twin", done = false, note = "Invoice note", revision = "r2" },
            } },
            commands = { [tasks] = { finish = { done = true } } },
        })
    end
    local page = mount(reversed)
    local sibling = assert(page:record(tasks, other))
    local original = assert(page:record(tasks, row))

    page:open_editor(editor, row)
    app:assert_text(open_text)
    app:resize(after, 844)
    local wrong = pcall(function() page:press_editor(another, row, "review") end)
    t.equal(wrong, false)
    wrong = pcall(function() page:press_editor(editor, other, "review") end)
    t.equal(wrong, false)
    wrong = pcall(function() page:press_editor(editor, row, "save") end)
    t.equal(wrong, false)
    t.equal(page:stats().operations, 0)
    t.equal(page:press_editor(editor, row, "review") == nil, true)
    app:assert_text(save_text)
    local request = assert(page:press_editor(editor, row, "save"))
    t.equal(request.record, row)
    t.equal(request.expected, expected)
    t.equal(request.command, "finish")
    app:assert_text("waiting")
    t.equal(page:stats().operations, 1)
    t.equal(page:stats().writes, 0)

    if outcome == "conflict" then
        local changed = table.clone(original)
        changed.revision = "some-other-write"
        page:replace_record(tasks, changed)
        t.equal(page:deliver(request).status, "conflict")
        app:assert_text("conflict")
        t.equal(page:record(tasks, row), changed)
        t.equal(page:stats().writes, 0)
    elseif outcome == "denied" then
        t.equal(page:deliver(request, {reject = true}).status, "denied")
        app:assert_text("denied")
        t.equal(page:record(tasks, row), original)
        t.equal(page:stats().writes, 0)
    else
        local held = page:deliver(request, {
            order = if data_first then "data_first" else "answer_first",
            hold_answer = true,
            hold_refresh = not data_first,
        })
        t.equal(held.status, "waiting")
        app:assert_text("waiting")
        t.equal(page:stats().writes, 1)
        if outcome == "detached" then
            page:detach()
        end
        page:release(request, "answer")
        if not data_first then
            page:release(request, "refresh")
        end
        if outcome ~= "detached" then
            app:assert_text("applied")
        end
        local stored = assert(page:record(tasks, row))
        t.equal(stored.done, true)
        t.equal(stored.note, original.note)
        assert(stored.revision ~= original.revision)
        t.equal(page:deliver(request).id, request.id)
        t.equal(page:record(tasks, row), stored)
        t.equal(page:stats().writes, 1)
    end
    t.equal(page:record(tasks, other), sibling)
    local fresh = mount(not reversed)
    local replay = pcall(function() fresh:deliver(request) end)
    t.equal(replay, false)
    t.equal(fresh:record(tasks, row), original)
    t.equal(fresh:record(tasks, other), sibling)
    t.equal(fresh:stats().writes, 0)
end, {cases = 40})
