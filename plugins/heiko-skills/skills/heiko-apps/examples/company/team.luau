-- What the page needs to know, out of what heiko lets an app read.
local team = {}

local DAY = 24 * 60 * 60
-- Work this recent is still going on, when its agent is working.
local RECENT = 10 * 60

-- The agent that leads: ceo, or the first one.
function team.lead(ctx): string?
	local first = nil
	for _, agent in ctx.agents or {} do
		if agent.name == "ceo" then
			return "ceo"
		end
		first = first or agent.name
	end
	return first
end

-- A question for the person, and not only a note.
local ASKS = { ask = true, repository = true, reminder = true }

function team.notices(ctx): ({ any }, { any })
	local asks, notes = {}, {}
	for _, notice in ctx.notices or {} do
		table.insert(if ASKS[notice.kind] then asks else notes, notice)
	end
	local function oldest(a, b)
		return (a.at or 0) < (b.at or 0)
	end
	table.sort(asks, oldest)
	table.sort(notes, oldest)
	return asks, notes
end

-- The sessions by id.
local function by_id(ctx): { [string]: any }
	local found = {}
	for _, session in (ctx.work or {}).sessions or {} do
		found[session.id] = session
	end
	return found
end

-- The issues done in the last day, the newest first. An issue is as old as
-- the last work on it.
function team.finished(ctx): { any }
	local sessions, done = by_id(ctx), {}
	for _, issue in ctx.issues or {} do
		if issue.status == "done" then
			local last = nil
			for _, run in issue.runs or {} do
				local session = sessions[run]
				if session and (last == nil or session.last > last.last) then
					last = session
				end
			end
			if last then
				table.insert(done, { title = issue.title, agent = last.agent, at = last.last, time = last.last_time, run = last.id })
			end
		end
	end
	table.sort(done, function(a, b)
		return a.at > b.at
	end)
	return done
end

function team.working(ctx): { string }
	local names = {}
	for _, agent in ctx.agents or {} do
		if agent.status == "working" then
			table.insert(names, agent.name)
		end
	end
	return names
end

-- The timers in the order they go off, and then the issues that wait.
function team.next(ctx): { any }
	local timers, issues = {}, {}
	for _, timer in ctx.schedules or {} do
		table.insert(timers, timer)
	end
	table.sort(timers, function(a, b)
		return (a.next or 0) < (b.next or 0)
	end)
	for _, issue in ctx.issues or {} do
		if issue.status == "ready" or issue.status == "blocked" then
			table.insert(issues, issue)
		end
	end
	table.sort(issues, function(a, b)
		if (a.priority or "") ~= (b.priority or "") then
			return (a.priority or "") < (b.priority or "")
		end
		return (a.created or 0) < (b.created or 0)
	end)
	local all = {}
	for _, timer in timers do
		table.insert(all, { timer = timer })
	end
	for _, issue in issues do
		table.insert(all, { issue = issue })
	end
	return all
end

-- Nobody is hired yet, and nothing waits for anyone.
function team.alone(ctx): boolean
	return #(ctx.agents or {}) <= 1 and #(ctx.issues or {}) == 0 and #(ctx.notices or {}) == 0
end

-- The agent works, or is about to read what it was told.
function team.busy(ctx, name: string): boolean
	for _, agent in ctx.agents or {} do
		if agent.name == name then
			return agent.status == "working" or (agent.status == "waiting" and (agent.queued or 0) > 0)
		end
	end
	return false
end

-- The window of time the work is drawn in: from the first work of the last
-- day on, and at least two hours.
function team.window(ctx): (number, number)
	local work = ctx.work or {}
	local to = work.now or 0
	local from = to - 2 * 60 * 60
	for _, session in work.sessions or {} do
		for _, span in session.spans or {} do
			from = math.min(from, span.from)
		end
	end
	return math.max(from, to - DAY), to
end

-- An agent's stretches of work, and the title of the last thing it did.
function team.worked(ctx, agent, from: number, to: number): ({ any }, string?)
	local spans, last = {}, nil
	for _, session in (ctx.work or {}).sessions or {} do
		if session.agent == agent.name then
			if last == nil or session.last > last.last then
				last = session
			end
			for _, span in session.spans or {} do
				if span.to > from then
					local now = agent.status == "working" and span.to >= to - RECENT
					table.insert(spans, {
						from = math.max(from, span.from),
						to = math.min(to, span.to),
						title = session.title,
						now = now,
					})
				end
			end
		end
	end
	table.sort(spans, function(a, b)
		return a.from < b.from
	end)
	return spans, if last then last.title else nil
end

return team
