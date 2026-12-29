-- Wake-ups are kept per workspace: what a chat schedules is in the store
-- of its own workspace and in no other's, a chat lists and cancels only
-- its workspace's, and the job, which is in no workspace, wakes the chats
-- of every workspace and lets go of each wake-up in the store it was in.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local wake = require("wake")
local h = require("test_support")

local OWNERS = { "alpha", "beta", "gamma" }
local NAMES = { "recheck", "merge" }
local START = h.NOW_UNIX
local iso = h.iso

-- A chat in each workspace, all called the same in their own stores'
-- keys' place (`chat`), and the host's run, whose job reaches them all.
local function open(chat_of)
	local m = { chat_of = chat_of, now = START, stores = {}, chats = {}, waiting = {}, woken = {} }
	for _, owner in ipairs(OWNERS) do
		m.stores[owner] = {}
		m.waiting[owner] = {}
	end
	for _, owner in ipairs(OWNERS) do
		m.chats[owner] = t.run({
			id = chat_of(owner),
			kind = "chat",
			owner = owner,
			now = iso(START),
			store = m.stores[owner],
			stores = m.stores,
		})
	end
	m.host = t.run({
		id = "host",
		owner = OWNERS[1],
		now = iso(START),
		store = m.stores[OWNERS[1]],
		stores = m.stores,
	})
	return m
end

local function own(owner)
	return "chat-" .. owner
end

-- The names of the wake-ups a turn starting in `owner`'s chat lists.
local function listed(m, owner)
	local run = m.chats[owner]
	run:start({ input = "Go on" })
	local names = {}
	for _, one in ipairs(run.state.waiting) do
		table.insert(names, one.name)
	end
	table.sort(names)
	return names
end

-- What the model says `owner` has waiting, as names and as store keys.
local function expected(m, owner)
	local names, keys = {}, {}
	for name in pairs(m.waiting[owner]) do
		table.insert(names, name)
		keys[wake.key(m.chat_of(owner), name)] = true
	end
	table.sort(names)
	return names, keys
end

local function check(m)
	for _, owner in ipairs(OWNERS) do
		local names, keys = expected(m, owner)
		t.equal(listed(m, owner), names, owner .. " lists another's wake-ups, or not its own")
		local found = {}
		for key in pairs(m.stores[owner]) do
			found[key] = true
		end
		t.equal(found, keys, "the store of " .. owner)
	end
end

t.machine("what a workspace's chat schedules is never in another workspace", {
	init = function()
		return open(own)
	end,
	rules = {
		schedule = {
			weight = 3,
			run = function(m, d)
				local owner, name = d(g.sampled_from(OWNERS)), d(g.sampled_from(NAMES))
				local after = d(g.integers({ min = 60, max = 7200 }))
				m.chats[owner]:tool("schedule", { name = name, note = owner .. "/" .. name, ["in"] = after .. "s" })
				m.waiting[owner][name] = m.now + after
			end,
		},
		cancel = function(m, d)
			local owner, name = d(g.sampled_from(OWNERS)), d(g.sampled_from(NAMES))
			local said = m.chats[owner]:tool("unschedule", { name = name })
			local had = m.waiting[owner][name] ~= nil
			t.equal(said, had and ("Cancelled `" .. name .. "`.") or ("Nothing is scheduled as `" .. name .. "`."))
			m.waiting[owner][name] = nil
		end,
		time_passes = function(m, d)
			m.now += d(g.integers({ min = 1, max = 3600 }))
			for _, run in pairs(m.chats) do
				run:at(iso(m.now))
			end
			m.host:at(iso(m.now))
		end,
		-- The job wakes each workspace's chat on what came due there, and
		-- only that goes from that owner's store.
		tick = {
			weight = 2,
			run = function(m)
				local due = {}
				for _, owner in ipairs(OWNERS) do
					for name, at in pairs(m.waiting[owner]) do
						if at <= m.now then
							due[own(owner)] = true
							m.waiting[owner][name] = nil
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
					-- Each note names the workspace that scheduled it.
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

-- Chats of two owners under one id and one wake-up name: the keys are
-- the same in both stores, and each still has only its own.
t.case("the same chat id and name in two owners are two wake-ups", function()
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

t.case("a wake-up due in one workspace leaves the others' waiting", function()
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
