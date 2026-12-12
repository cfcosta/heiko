local t = require("heiko").test
local g = t.gen
local tasks = t.service("tasks")

local widths = { 390, 719, 720, 960, 1099, 1100, 1440 }
local a = { id = "a", title = "Mail", done = false, revision = "r4" }
local b = { id = "b", title = "Invoice", done = false, revision = "r7" }

local function start(app, reverse)
	local page = t.mount(app, {
		project = "garden",
		records = { [tasks] = { a, b } },
		commands = { [tasks] = { finish = { done = true } } },
		reverse = reverse,
	})
	return page
end

local function model()
	return {
		rows = { a = table.clone(a), b = table.clone(b) },
		requests = {},
		writes = 0,
		notifications = 0,
	}
end

local function compare(page, expected)
	t.equal(page:record(tasks, "a"), expected.rows.a, "Mail authoritative state")
	t.equal(page:record(tasks, "b"), expected.rows.b, "Invoice authoritative state")
	local stats = page:stats()
	t.equal(stats.writes, expected.writes, "domain write count")
	t.equal(stats.notifications, expected.notifications, "completion count")
	local submitted = 0
	for _, request in pairs(expected.requests) do
		t.equal(page:state(request.handle), request.state, "pending operation state")
		submitted += 1
	end
	t.equal(stats.operations, submitted, "native operation count")
end

local function visible(app, row, completed)
	if completed then
		local standard = pcall(function()
			app:assert_text("Completed " .. row.title)
		end)
		if not standard then
			app:assert_text("Done " .. row.title)
		end
	else
		app:assert_text("Finish " .. row.title)
	end
end

local function submit(page, expected, target)
	local request = page:press(tasks.finish, target)
	t.equal(request.record, target, "tracked action target")
	t.equal(request.expected, expected.rows[target].revision, "frozen record revision")
	t.equal(request.project, "garden")
	t.equal(request.service, "garden-records.tasks")
	assert(expected.requests[request.id] == nil, "native operation ID repeated")
	local pending = { handle = request, state = "queued" }
	expected.requests[request.id] = pending
	return request, pending
end

local function changes(page, expected, target)
	local known = expected.rows[target]
	local stored = page:record(tasks, target)
	assert(type(stored.revision) == "string" and stored.revision ~= "" and stored.revision ~= known.revision, "the domain revision did not advance")
	known.revision = stored.revision
	known.done = true
	expected.writes += 1
end

local function scenario(app, args)
	app:resize(args.width, args.height)
	local page = start(app, args.reverse)
	local expected = model()
	local request, pending = submit(page, expected, args.target)
	local other_id = if args.target == "a" then "b" else "a"
	local other, other_pending = submit(page, expected, other_id)
	compare(page, expected)
	app:resize(args.after, args.height)
	compare(page, expected)

	t.equal(page:deliver(other, { reject = true }).status, "denied")
	other_pending.state = "rejected"
	expected.notifications += 1
	compare(page, expected)
	if args.outcome == "stale" then
		local newer = table.clone(expected.rows[args.target])
		newer.revision = "opaque-other-write"
		page:replace_record(tasks, newer)
		expected.rows[args.target] = newer
		t.equal(page:deliver(request).status, "conflict", "stale revision must conflict")
		pending.state = "conflict"
		expected.notifications += 1
		visible(app, newer, false)
	elseif args.outcome == "rejected" then
		t.equal(page:deliver(request, { reject = true }).status, "denied")
		pending.state = "rejected"
		expected.notifications += 1
		visible(app, expected.rows[args.target], false)
	else
		local answer = page:deliver(request, {
			order = args.order,
			hold_answer = args.order == "data_first",
			hold_refresh = args.order == "answer_first",
			delay_ms = args.delay,
		})
		t.equal(answer.id, request.id)
		local waits = args.delay > 0 or args.order == "data_first"
		t.equal(answer.status, if waits then "waiting" else "ok")
		changes(page, expected, args.target)
		pending.state = if waits then "waiting" else "applied_awaiting_refresh"
		compare(page, expected)
		if args.delay > 0 then
			page:advance(args.delay)
			if args.order == "answer_first" then
				pending.state = "applied_awaiting_refresh"
			end
			compare(page, expected)
		end
		local before_result = args.order == "data_first"
		visible(app, expected.rows[args.target], before_result)
		page:release(request, if before_result then "answer" else "refresh")
		pending.state = "complete"
		expected.notifications += 1
		visible(app, expected.rows[args.target], true)
		compare(page, expected)
		t.equal(page:deliver(request).status, "ok", "duplicate result")
	end
	compare(page, expected)
	app:assert_layout_clean()

	local fresh = start(app, not args.reverse)
	local accepted = pcall(function()
		fresh:deliver(request)
	end)
	assert(not accepted, "the previous mount's request escaped")
	compare(fresh, model())
end

t.screen("checklist uses the same records at all seven breakpoints", function(app)
	for i, width in ipairs(widths) do
		scenario(app, {
			width = width,
			after = widths[#widths - i + 1],
			height = 844,
			reverse = i % 2 == 0,
			target = if i % 2 == 0 then "a" else "b",
			outcome = "success",
			order = if i % 3 == 0 then "data_first" else "answer_first",
			delay = i % 4,
		})
	end
end)

t.screen("same-index revision change retains the submitted base", function(app)
	scenario(app, {
		width = 390,
		after = 390,
		height = 844,
		reverse = false,
		target = "b",
		outcome = "stale",
		order = "answer_first",
		delay = 0,
	})
end)

t.screen_property("checklist workflow agrees with authoritative rows and a pending map", function(draw, app)
	scenario(app, {
		width = draw(g.sampled_from(widths)),
		after = draw(g.sampled_from(widths)),
		height = draw(g.sampled_from({ 844, 900 })),
		reverse = draw(g.booleans()),
		target = draw(g.sampled_from({ "b", "a" })),
		outcome = draw(g.sampled_from({ "success", "stale", "rejected" })),
		order = draw(g.sampled_from({ "answer_first", "data_first" })),
		delay = draw(g.integers({ min = 0, max = 10 })),
	})
end)
