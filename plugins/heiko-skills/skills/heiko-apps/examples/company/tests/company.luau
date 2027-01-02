local t = require("heiko").test
local app = require("app")
local team = require("team")
local words = require("words")

local NOW = 1798900800

local function agent(name: string, more: any)
	local made = { name = name, purpose = "", status = "waiting", paused = false, queued = 0, used_today = 0, daily_cap = 1000000, grant_tokens = 0 }
	for key, value in more or {} do
		made[key] = value
	end
	return made
end

local function days(today: number)
	local list = {}
	for at, day in { "Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat" } do
		table.insert(list, { day = day, date = "2026-12-" .. (26 + at), tokens = if at == 7 then today else 1000 * at })
	end
	return list
end

local function context(more: any)
	local ctx = {
		agents = { agent("ceo") },
		notices = {},
		schedules = {},
		issues = {},
		apps = { { id = "company", title = "Company" } },
		work = { now = NOW, time = "08:40", sessions = {}, hours = {}, days = days(0) },
		connected = { repositories = 0, github = "", phones = 0, tools = 0 },
	}
	for key, value in more or {} do
		ctx[key] = value
	end
	return ctx
end

-- Every piece of the page, the body first and then what is beside it.
local function pieces(ctx: any): { any }
	local page = app.view({}, ctx).pages[1]
	local found = {}
	local function visit(piece: any)
		table.insert(found, piece)
		for _, child in piece.children or {} do
			visit(child)
		end
	end
	visit(page.body)
	if page.aside then
		visit(page.aside)
	end
	return found
end

local function kinds(list: { any }, kind: string): { any }
	local found = {}
	for _, piece in list do
		if piece.piece == kind then
			table.insert(found, piece)
		end
	end
	return found
end

local function busy_morning()
	return context({
		agents = {
			agent("ceo", { used_today = 250000 }),
			agent("engineering-lead", { status = "working" }),
			agent("quality-reviewer", { status = "at_cap", used_today = 1000000 }),
		},
		notices = {
			{ agent = "ceo", id = "n1", at = 1, kind = "note", text = "The week is planned.\nMore below." },
			{ agent = "engineering-lead", id = "n2", at = 3, kind = "ask", text = "Which one first?", choices = { "The parser", "The cache" } },
			{ agent = "engineering-lead", id = "n3", at = 2, kind = "repository", text = "I need to read it.", repo = "me/notes" },
		},
		schedules = { { agent = "ceo", name = "week", note = "Plan the week", next = NOW + 60, next_local = "2027-01-02 09:00" } },
		issues = {
			{ id = "is-1", owner = "engineering-lead", title = "Read the parser", status = "done", priority = "P2", created = 1, runs = { "r1" } },
			{ id = "is-2", owner = "ceo", title = "Write the release notes", status = "blocked", priority = "P1", created = 2, runs = {} },
			{ id = "is-3", owner = "ceo", title = "Old work", status = "done", priority = "P2", created = 1, runs = { "gone" } },
		},
		apps = { { id = "company", title = "Company" }, { id = "customers", title = "Customers" } },
		work = {
			now = NOW,
			time = "08:40",
			hours = { { at = NOW - 2400, time = "08:00" } },
			days = days(2300000),
			sessions = {
				{ id = "r2", agent = "engineering-lead", title = "Fix the parser", last = NOW - 60, last_time = "08:39", tokens = 10, spans = { { from = NOW - 3000, to = NOW - 60 } } },
				{ id = "r1", agent = "engineering-lead", title = "Read the parser", last = NOW - 5000, last_time = "07:16", tokens = 10, spans = { { from = NOW - 6000, to = NOW - 5000 } } },
			},
		},
	})
end

t.case("asks what a person does before there is a team", function()
	local all = pieces(context())
	local tiles = kinds(all, "tile")
	t.equal(#tiles, 3)
	t.contains(kinds(all, "title")[1].text, "What do you spend most of your time on?")
	t.equal(#kinds(all, "open"), 4)
end)

t.case("a picked answer goes to ceo", function()
	for _, tile in kinds(pieces(context()), "tile") do
		local _, effects = app.update({}, tile.action, tile.args, {}, context())
		t.equal(#effects, 1)
		t.equal(effects[1].effect, "say")
		t.equal(effects[1].agent, "ceo")
	end
end)

t.case("says that ceo is on it while it works, and asks again when nothing came", function()
	for _, state in { { status = "working" }, { queued = 1 } } do
		local all = pieces(context({ agents = { agent("ceo", state) } }))
		t.equal(kinds(all, "title")[1].text, "I'm on it.")
		t.equal(#kinds(all, "tile"), 0)
	end
	t.equal(#kinds(pieces(context()), "tile"), 3)
end)

t.case("hides what is connected already", function()
	local connected = { repositories = 2, github = "someone", phones = 1, tools = 0 }
	local opens = kinds(pieces(context({ connected = connected })), "open")
	t.equal(#opens, 1)
	t.equal(opens[1].to, "plugins")
	connected.tools = 1
	t.equal(app.view({}, context({ connected = connected })).pages[1].aside, nil)
end)

t.case("puts questions before notes, and the oldest first", function()
	local all = pieces(busy_morning())
	t.equal(kinds(all, "title")[1].text, "Good morning. Two things need you, and one finished in the last day.")
	local cards = {}
	for _, item in kinds(all, "item") do
		if item.card then
			table.insert(cards, item.title)
		end
	end
	t.equal(table.concat(cards, "|"), "I need to read it.|Which one first?|The week is planned.")
end)

t.case("answers a question with the button's words", function()
	local buttons = kinds(pieces(busy_morning()), "button")
	t.equal(buttons[1].label, "The parser")
	local _, effects = app.update({}, buttons[1].action, buttons[1].args, {}, busy_morning())
	t.equal(effects[1].effect, "answer_notice")
	t.equal(effects[1].answer, "The parser")
	t.equal(effects[1].notice, "n2")
	local _, dismissed = app.update({}, "dismiss", { agent = "ceo", notice = "n1" }, {}, busy_morning())
	t.equal(dismissed[1].effect, "dismiss_notice")
end)

t.case("a long answer is sent whole though its button is short", function()
	local ctx = busy_morning()
	local long = string.rep("word ", 30) .. "end"
	ctx.notices[2].choices = { long }
	local button = kinds(pieces(ctx), "button")[1]
	t.equal(#button.label <= 44, true)
	t.equal(button.args.answer, long)
end)

t.case("shows who worked when, and how near each daily limit is", function()
	local lanes = kinds(pieces(busy_morning()), "lanes")[1]
	t.equal(#lanes.rows, 3)
	t.equal(lanes.rows[1].share, 25)
	t.equal(lanes.rows[3].detail, "Stopped at its daily limit")
	local lead = lanes.rows[2]
	t.equal(lead.detail, "Waiting for your answer")
	t.equal(#lead.spans, 2)
	t.equal(lead.spans[1].tone, "neutral")
	t.equal(lead.spans[2].tone, "good")
end)

t.case("lists only what was finished in the last day", function()
	local done = team.finished(busy_morning())
	t.equal(#done, 1)
	t.equal(done[1].title, "Read the parser")
	t.equal(done[1].time, "07:16")
end)

t.case("next are the timers and then the open issues", function()
	local list = team.next(busy_morning())
	t.equal(#list, 2)
	t.equal(list[1].timer.name, "week")
	t.equal(list[2].issue.id, "is-2")
end)

t.case("the busiest day still fits in a page", function()
	local long = string.rep("A very long line of words ", 12)
	local agents, notices, schedules, issues, sessions, apps = {}, {}, {}, {}, {}, {}
	for a = 1, 30 do
		local name = "agent-with-a-long-name-" .. a
		table.insert(agents, agent(name, { status = "working" }))
		table.insert(apps, { id = "app-" .. a, title = "App with a rather long title " .. a })
		table.insert(schedules, { agent = name, name = "timer", note = long, next = a, next_local = "2027-01-02 09:00" })
		table.insert(notices, { agent = name, id = "n" .. a, at = a, kind = "ask", text = long, choices = { long, long, long } })
		for k = 1, 8 do
			local id = a .. "-" .. k
			local spans = {}
			for at = 1, 12 do
				local from = NOW - 86000 + (k * 12 + at) * 700
				table.insert(spans, { from = from, to = from + 60 })
			end
			table.insert(sessions, { id = id, agent = name, title = long, last = NOW - k, last_time = "08:00", tokens = 1, spans = spans })
			table.insert(issues, { id = "is-" .. id, owner = name, title = long, status = "done", priority = "P1", created = k, runs = { id } })
		end
	end
	local ctx = context({ agents = agents, notices = notices, schedules = schedules, issues = issues, apps = apps })
	ctx.work.sessions = sessions
	local size = #json.encode(app.view({}, ctx))
	t.equal(size < 24 * 1024, true, `the page has {size} bytes`)
end)

t.case("works before heiko has told it anything", function()
	t.equal(kinds(pieces({}), "title")[1].text, "Hello. Nothing needs you.")
end)

t.case("cuts a line between words and never inside a character", function()
	t.equal(words.line("one two three", 9), "one two…")
	t.equal(words.line("  first\nsecond", 20), "first")
	t.equal(words.line("ééééé", 5), "éé…")
	t.equal(words.line(nil, 5), "")
end)

t.case("greets by the hour", function()
	for time, said in { ["04:59"] = "Good evening.", ["05:00"] = "Good morning.", ["12:00"] = "Good afternoon.", ["18:00"] = "Good evening." } do
		t.equal(words.greeting(time), said)
	end
end)

t.case("says what goes on when nothing needs the person", function()
	t.equal(words.headline(0, 0, {}), "Nothing needs you.")
	t.equal(words.headline(1, 0, {}), "One thing needs you.")
	t.equal(words.headline(0, 1, {}), "One thing finished in the last day. Nothing needs you.")
	t.equal(words.headline(0, 0, { "ceo" }), "ceo is working. Nothing needs you.")
	t.equal(words.headline(12, 0, {}), "12 things need you.")
end)
