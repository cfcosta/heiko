-- The page of a team at work.
local ui = require("heiko").ui
local team = require("team")
local welcome = require("welcome")
local words = require("words")

local home = {}

local MAX_CARDS, MAX_NEXT, MAX_FINISHED, MAX_ROWS = 6, 6, 6, 12
-- A page has a limit of 32 KiB, which a busy day must not reach.
local MAX_SPANS = 8

local function answer(notice, text: string, kind: any)
	return ui.button(words.line(text, 40), "answer", { agent = notice.agent, notice = notice.id, answer = text }, kind)
end

local function ask_card(notice)
	local controls = {}
	local choices = notice.choices or {}
	if notice.kind == "ask" and #choices > 0 and #choices <= 3 then
		for at, choice in choices do
			table.insert(controls, answer(notice, choice, if at == 1 then "primary" else "plain"))
		end
	else
		local label = if notice.kind == "repository" then "Review" elseif notice.kind == "reminder" then "Look" else "Answer"
		table.insert(controls, ui.open(label, { agent = notice.agent }, "primary"))
	end
	return ui.item(words.line(notice.text, 160), {
		card = true,
		face = { agent = notice.agent },
		detail = notice.agent .. (if notice.kind == "repository" then " asks to use a repository" else ""),
		children = controls,
	})
end

local function note_card(notice)
	return ui.item(words.line(notice.text, 160), {
		card = true,
		face = { agent = notice.agent },
		detail = notice.agent,
		children = {
			ui.open("Look", { agent = notice.agent }),
			ui.button("Dismiss", "dismiss", { agent = notice.agent, notice = notice.id }, "ghost"),
		},
	})
end

local STATES = {
	paused = "Paused",
	at_cap = "Stopped at its daily limit",
	broken = "Needs a repair",
}

local function doing(agent, last: string?, asked: { [string]: boolean }): string
	local state = STATES[agent.status]
	if state then
		return state
	elseif asked[agent.name] then
		return "Waiting for your answer"
	elseif (last or "") ~= "" then
		return words.line(last, 26)
	elseif agent.status == "working" then
		return "Working"
	end
	return "Nothing to do"
end

-- At most six marks, on hours that divide the day.
local function ticks(ctx, from: number, to: number)
	local inside = {}
	for _, hour in (ctx.work or {}).hours or {} do
		if hour.at >= from and hour.at <= to then
			table.insert(inside, hour)
		end
	end
	local every = 1
	for _, step in { 1, 2, 3, 4, 6 } do
		every = step
		if #inside / step <= 6 then
			break
		end
	end
	local marks = {}
	for _, hour in inside do
		if (tonumber(string.sub(hour.time, 1, 2)) or 0) % every == 0 then
			table.insert(marks, { at = hour.at, label = hour.time })
		end
	end
	return marks
end

local function work(ctx, asked: { [string]: boolean })
	if #((ctx.work or {}).sessions or {}) == 0 then
		return nil
	end
	local from, to = team.window(ctx)
	local rows = {}
	for _, agent in ctx.agents or {} do
		if #rows < MAX_ROWS then
			local worked, last = team.worked(ctx, agent, from, to)
			local spans = {}
			for _, span in worked do
				-- A name needs room to be read.
				local wide = (span.to - span.from) / (to - from) >= 0.1
				table.insert(spans, {
					from = span.from,
					to = span.to,
					label = if wide and (span.title or "") ~= "" then words.line(span.title, 40) else nil,
					tone = if span.now then "good" else "neutral",
				})
			end
			-- The newest work stays.
			while #spans > MAX_SPANS do
				table.remove(spans, 1)
			end
			local cap = (agent.daily_cap or 0) + (agent.grant_tokens or 0)
			table.insert(rows, {
				title = agent.name,
				face = { agent = agent.name },
				detail = doing(agent, last, asked),
				spans = spans,
				share = if cap > 0 then math.clamp(math.floor((agent.used_today or 0) / cap * 100 + 0.5), 0, 100) else nil,
			})
		end
	end
	if #rows == 0 then
		return nil
	end
	return ui.stack({
		ui.heading("Work"),
		ui.lanes({ from = from, to = to, ticks = ticks(ctx, from, to), rows = rows, share = "Daily limit" }),
	})
end

local function next_up(ctx)
	local rows = { ui.heading("Next") }
	for _, entry in team.next(ctx) do
		if #rows > MAX_NEXT then
			break
		end
		local timer, issue = entry.timer, entry.issue
		if timer then
			local when = string.match(tostring(timer.next_local or ""), "%d%d:%d%d") or ""
			table.insert(rows, ui.item(words.line(if (timer.note or "") ~= "" then timer.note else timer.name, 120), {
				face = { icon = "clock" },
				note = timer.agent .. (if when ~= "" then ", " .. when else ""),
			}))
		else
			table.insert(rows, ui.item(words.line(issue.title, 120), {
				face = { icon = "issue" },
				note = issue.owner .. (if issue.status == "blocked" then ", blocked" else ""),
			}))
		end
	end
	return if #rows > 1 then ui.stack(rows) else nil
end

local function finished_rows(finished)
	if #finished == 0 then
		return nil
	end
	local rows = { ui.heading("Finished") }
	for at, entry in finished do
		if at > MAX_FINISHED then
			break
		end
		table.insert(rows, ui.item(words.line(entry.title, 120), {
			face = { agent = entry.agent },
			detail = entry.agent .. ", " .. entry.time,
			children = { ui.open("Look", { session = entry.run }, "ghost") },
		}))
	end
	return ui.stack(rows)
end

local function apps(ctx)
	local rows = { ui.heading("Apps") }
	for _, app in ctx.apps or {} do
		if app.id ~= "company" and #rows <= 6 then
			table.insert(rows, ui.item(app.title, {
				face = { app = app.title },
				children = { ui.open("Open", { app = app.id }, "ghost") },
			}))
		end
	end
	return if #rows > 1 then ui.stack(rows) else nil
end

local function tokens(ctx)
	local days = (ctx.work or {}).days or {}
	local most, series = 0, {}
	for at, day in days do
		most = math.max(most, day.tokens)
		table.insert(series, { label = day.day, value = day.tokens, tone = if at == #days then "info" else "neutral" })
	end
	if most == 0 then
		return nil
	end
	return ui.stack({
		ui.item("Tokens", { note = words.tokens(days[#days].tokens) .. " today" }),
		ui.chart("columns", series),
	})
end

local function put(list, piece)
	if piece then
		table.insert(list, piece)
	end
end

function home.page(ctx)
	local asks, notes = team.notices(ctx)
	local finished = team.finished(ctx)
	local asked = {}
	for _, notice in asks do
		asked[notice.agent] = true
	end
	local headline = words.headline(#asks, #finished, team.working(ctx))
	local body = { ui.title(words.greeting((ctx.work or {}).time) .. " " .. headline) }
	local cards = {}
	for _, notice in asks do
		if #cards < MAX_CARDS then
			table.insert(cards, ask_card(notice))
		end
	end
	for _, notice in notes do
		if #cards < MAX_CARDS then
			table.insert(cards, note_card(notice))
		end
	end
	put(body, if #cards > 0 then ui.stack(cards) else nil)
	put(body, work(ctx, asked))
	put(body, next_up(ctx))
	local aside = {}
	put(aside, finished_rows(finished))
	put(aside, apps(ctx))
	put(aside, tokens(ctx))
	put(aside, welcome.connect(ctx, "Still to connect"))
	return ui.stack(body), if #aside > 0 then ui.stack(aside) else nil
end

return home
