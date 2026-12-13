-- Shared test harness helpers and fixture builders for heiko-issues tests.
-- Not required by src/plugin.luau, so it is never loaded at runtime.
local heiko = require("heiko")
local beads = require("beads")

local H = {}

local function test_api()
	return heiko.test
end

function H.book(run)
	return run:project_data().issues
end

function H.ids(list)
	local out = {}
	for _, issue in ipairs(list) do
		table.insert(out, issue.id)
	end
	return out
end

function H.listed(run, id)
	for _, issue in ipairs(H.book(run).issues) do
		if issue.id == id then
			return issue
		end
	end
	error("the book does not list " .. tostring(id), 0)
end

function H.move_of(run, id)
	for _, move in ipairs(H.book(run).moves) do
		if move.issue == id then
			return move
		end
	end
	return nil
end

function H.confirm(run, id)
	local move = H.move_of(run, id)
	test_api().equal(move ~= nil, true, "a move waits for " .. id)
	run:action(move.confirm.action, move.confirm.args)
end

function H.refuse(run, id)
	local move = H.move_of(run, id)
	test_api().equal(move ~= nil, true, "a move waits for " .. id)
	run:action(move.refuse.action, move.refuse.args)
end

function H.open_in(run, id, title, description, opts)
	local cfg = { id = id, store = run.store }
	if opts then
		for k, v in pairs(opts) do
			cfg[k] = v
		end
	end
	return test_api().run(cfg):tool("issue_open", { title = title, description = description }).issue.id
end

function H.finish(run, id, reason)
	run:tool("issue_propose", { id = id, to = "done", reason = reason or "done" })
	H.confirm(run, id)
end

function H.save_issue(run, text)
	local before = {}
	for key in pairs(run.store) do
		if string.sub(key, 1, 6) == "issue/" then
			before[key] = true
		end
	end
	run:action("save", { text = text })
	for key, issue in pairs(run.store) do
		if string.sub(key, 1, 6) == "issue/" and not before[key] then
			return issue.id
		end
	end
	error("save did not create an issue", 0)
end

function H.pair(now_person, now_run)
	local store = {}
	local t = test_api()
	local person = t.run({ id = "person", store = store, now = now_person })
	local run = t.run({ id = "r1", store = store, now = now_run or now_person })
	return store, person, run
end

function H.auto_start_run(id, store, next_run)
	return test_api().run({
		id = id,
		store = store,
		chats = {
			start = function(chat)
				return { run = next_run, repo = chat.repo }
			end,
		},
	})
end

function H.beads_text(run)
	local all = {}
	for key, value in pairs(run.store) do
		if string.sub(key, 1, 6) == "issue/" then
			all[value.id] = value
		end
	end
	return beads.export(all)
end

function H.clone_json(value)
	return json.decode(json.encode(value))
end

function H.make_issue(fields)
	local created = fields.created or 1793700000
	local issue = {
		id = fields.id,
		title = fields.title or "",
		description = "",
		criteria = {},
		type = "task",
		priority = 2,
		column = "ready",
		maker = "person",
		runs = {},
		labels = {},
		comments = {},
		links = {},
		created = created,
		updated = fields.updated or created,
	}
	for k, v in pairs(fields) do
		issue[k] = v
	end
	return issue
end

function H.make_pr(repo, number, fields)
	local pr = {
		repo = repo,
		number = number,
		url = "https://github.com/" .. repo .. "/pull/" .. tostring(number),
		state = "open",
	}
	if fields then
		for k, v in pairs(fields) do
			pr[k] = v
		end
	end
	return pr
end

function H.make_gh(repo, number, title, url)
	return {
		repo = repo,
		number = number,
		title = title,
		url = url or ("https://github.com/" .. repo .. "/issues/" .. tostring(number)),
	}
end

return H
