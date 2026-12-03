-- Wake-ups are kept per project: what a chat schedules is in the store
-- of its own project and in no other's, a chat lists and cancels only
-- its project's, and the job, which is in no project, wakes the chats
-- of every project and lets go of each wake-up in the store it was in.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local wake = require("wake")

local PROJECTS = { "alpha", "beta", "gamma" }
local NAMES = { "recheck", "merge" }

-- 2026-01-05 09:00 UTC.
local START = 1767603600

-- `unix` as an ISO time, in UTC.
local function iso(unix)
	local days, seconds = unix // 86400, unix % 86400
	local z = days + 719468
	local era = z // 146097
	local doe = z - era * 146097
	local yoe = (doe - doe // 1460 + doe // 36524 - doe // 146096) // 365
	local doy = doe - (365 * yoe + yoe // 4 - yoe // 100)
	local mp = (5 * doy + 2) // 153
	local d = doy - (153 * mp + 2) // 5 + 1
	local m = mp < 10 and mp + 3 or mp - 9
	local y = yoe + era * 400 + (m <= 2 and 1 or 0)
	return string.format(
		"%04d-%02d-%02dT%02d:%02d:%02dZ",
		y,
		m,
		d,
		seconds // 3600,
		seconds % 3600 // 60,
		seconds % 60
	)
end

-- A chat in each project, all called the same in their own stores'
-- keys' place (`chat`), and the host's run, whose job reaches them all.
local function open(chat_of)
	local m = { chat_of = chat_of, now = START, stores = {}, chats = {}, waiting = {}, woken = {} }
	for _, project in ipairs(PROJECTS) do
		m.stores[project] = {}
		m.waiting[project] = {}
	end
	for _, project in ipairs(PROJECTS) do
		m.chats[project] = t.run({
			id = chat_of(project),
			kind = "chat",
			project = project,
			now = iso(START),
			store = m.stores[project],
			stores = m.stores,
		})
	end
	m.host = t.run({
		id = "host",
		project = PROJECTS[1],
		now = iso(START),
		store = m.stores[PROJECTS[1]],
		stores = m.stores,
	})
	return m
end

local function own(project)
	return "chat-" .. project
end

-- The names of the wake-ups a turn starting in `project`'s chat lists.
local function listed(m, project)
	local run = m.chats[project]
	run:start({ input = "Go on" })
	local names = {}
	for _, one in ipairs(run.state.waiting) do
		table.insert(names, one.name)
	end
	table.sort(names)
	return names
end

-- What the model says `project` has waiting, as names and as store keys.
local function expected(m, project)
	local names, keys = {}, {}
	for name in pairs(m.waiting[project]) do
		table.insert(names, name)
		keys[wake.key(m.chat_of(project), name)] = true
	end
	table.sort(names)
	return names, keys
end

local function check(m)
	for _, project in ipairs(PROJECTS) do
		local names, keys = expected(m, project)
		t.equal(listed(m, project), names, project .. " lists another's wake-ups, or not its own")
		local found = {}
		for key in pairs(m.stores[project]) do
			found[key] = true
		end
		t.equal(found, keys, "the store of " .. project)
	end
end

t.machine("what a project's chat schedules is never in another project", {
	init = function()
		return open(own)
	end,
	rules = {
		schedule = {
			weight = 3,
			run = function(m, d)
				local project, name = d(g.sampled_from(PROJECTS)), d(g.sampled_from(NAMES))
				local after = d(g.integers({ min = 60, max = 7200 }))
				m.chats[project]:tool("schedule", { name = name, note = project .. "/" .. name, ["in"] = after .. "s" })
				m.waiting[project][name] = m.now + after
			end,
		},
		cancel = function(m, d)
			local project, name = d(g.sampled_from(PROJECTS)), d(g.sampled_from(NAMES))
			local said = m.chats[project]:tool("unschedule", { name = name })
			local had = m.waiting[project][name] ~= nil
			t.equal(said, had and ("Cancelled `" .. name .. "`.") or ("Nothing is scheduled as `" .. name .. "`."))
			m.waiting[project][name] = nil
		end,
		time_passes = function(m, d)
			m.now += d(g.integers({ min = 1, max = 3600 }))
			for _, run in pairs(m.chats) do
				run:at(iso(m.now))
			end
			m.host:at(iso(m.now))
		end,
		-- The job wakes each project's chat on what came due there, and
		-- only that goes from that project's store.
		tick = {
			weight = 2,
			run = function(m)
				local due = {}
				for _, project in ipairs(PROJECTS) do
					for name, at in pairs(m.waiting[project]) do
						if at <= m.now then
							due[own(project)] = true
							m.waiting[project][name] = nil
						end
					end
				end
				local before = #m.host.woken
				m.host:job("wake")
				local woke = {}
				for at = before + 1, #m.host.woken do
					local one = m.host.woken[at]
					t.equal(woke[one.run], nil, one.run .. " woke twice in one tick")
					woke[one.run] = true
					-- Each note names the project that scheduled it.
					for _, note in ipairs(wake.parse(one.text)) do
						t.equal(string.sub(note.note, 1, #one.run - 5), string.sub(one.run, 6))
					end
				end
				t.equal(woke, due)
			end,
		},
	},
	invariant = check,
})

-- Chats of two projects under one id and one wake-up name: the keys are
-- the same in both stores, and each still has only its own.
t.case("the same chat id and name in two projects are two wake-ups", function()
	local m = open(function()
		return "r1"
	end)
	m.chats.alpha:tool("schedule", { name = "recheck", note = "Alpha's", ["in"] = "2h" })
	t.equal(listed(m, "beta"), {})
	t.equal(m.stores.beta, {})
	m.chats.beta:tool("schedule", { name = "recheck", note = "Beta's", ["in"] = "3h" })
	t.equal(m.stores.alpha["wake/r1/recheck"].note, "Alpha's")
	t.equal(m.stores.beta["wake/r1/recheck"].note, "Beta's")
	t.equal(m.chats.beta:tool("unschedule", { name = "recheck" }), "Cancelled `recheck`.")
	t.equal(listed(m, "alpha"), { "recheck" })
	t.equal(m.chats.gamma:tool("unschedule", { name = "recheck" }), "Nothing is scheduled as `recheck`.")
	t.equal(m.stores.alpha["wake/r1/recheck"].note, "Alpha's")
end)

t.case("a wake-up due in one project leaves the others' waiting", function()
	local m = open(own)
	m.chats.alpha:tool("schedule", { name = "merge", note = "alpha/merge", ["in"] = "1m" })
	m.chats.beta:tool("schedule", { name = "merge", note = "beta/merge", ["in"] = "2h" })
	m.host:at(iso(START + 60))
	m.host:job("wake")
	t.equal(#m.host.woken, 1)
	t.equal(m.host.woken[1].run, "chat-alpha")
	t.equal(m.stores.alpha, {})
	t.equal(m.stores.beta["wake/chat-beta/merge"].note, "beta/merge")
	t.equal(m.stores.gamma, {})
end)
