-- The constitution's items in a project's inbox (ADR 0075): a final
-- answer a rule holds for the person is one item of its run, from when
-- it is held until the person sends it back or lets it through; a call
-- a rule flagged, and an answer the rules sent back on their own, are
-- none.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local inbox = require("inbox")

local RUNS = { "r1", "r2", "r3" }

local R6 = "The final answer names the tests that ran and their result."
local R7 = "The final answer says what was left undone."

-- A constitution of the rules on the final answer `texts`, and one on
-- shell commands, the last; an answer goes back on its own `max_holds`
-- times.
local function constitution(texts, max_holds)
	local list = {}
	for n, text in ipairs(texts) do
		table.insert(list, { id = "R" .. (5 + n), text = text, on = { "final answer" }, review = 0.4, block = 0.75 })
	end
	table.insert(list, { id = "R1", text = "Never delete outside target/.", on = { "exec_command.cmd" }, review = 0.3, block = 0.9 })
	return { on_error = "allow", max_holds = max_holds or 0, rules = list }
end

-- The run `id` on `store`, the decider scoring every question `score`;
-- `steer` answers a chat that is steered.
local function run_on(store, id, score, steer)
	return t.run({
		id = id,
		project = "heiko-agent",
		store = store,
		chats = { steer = steer },
		decide = {
			ask = function(request)
				local answers = {}
				for question in pairs(request.questions) do
					answers[question] = { probability = score or 0.1 }
				end
				return answers, 0
			end,
		},
	})
end

-- The run `id` answers `text`, the decider scoring it `score`.
local function answers(store, id, score, text)
	local r = run_on(store, id, score)
	r:start({ input = "Make the HTTP client honor retry-after on 429s" })
	local out = r:before_stop({ text = text, turn = 1, reason = "stop" })
	r:run_end({ stop = "Stop", text = "" })
	return out
end

local function items_of(store)
	return run_on(store, "viewer"):project_data().inbox
end

-- The queue's keys of final answers, by run, oldest first.
local function held_in(store)
	local keys = {}
	for key, item in pairs(store) do
		if string.sub(key, 1, 7) == "review/" and item.tool == nil then
			table.insert(keys, key)
		end
	end
	table.sort(keys)
	local by_run = {}
	for _, key in ipairs(keys) do
		local run = store[key].run
		by_run[run] = by_run[run] or {}
		table.insert(by_run[run], key)
	end
	return by_run
end

t.machine("a held final answer is its run's one item until the person answers it", {
	init = function(draw)
		return {
			store = { constitution = constitution(draw(g.sampled_from({ { R6 }, { R6, R7 } })), 0) },
			-- Each run's waiting answers, by the queue's keys, as the model
			-- has them, and the id its item waits under.
			waits = {},
			ids = {},
			steered = {},
			n = 0,
		}
	end,
	steps = 30,
	rules = {
		-- A run answers: past a rule's review mark, the answer is held
		-- for the person; under it, nothing waits.
		answers = {
			weight = 3,
			run = function(w, draw)
				local run = draw(g.sampled_from(RUNS))
				local score = draw(g.sampled_from({ 0.1, 0.6, 0.95 }))
				w.n += 1
				local before = held_in(w.store)[run] or {}
				t.equal(answers(w.store, run, score, "Done, take " .. w.n .. "."), nil, "with no holds left, the answer stands")
				local after = held_in(w.store)[run] or {}
				if score < 0.4 then
					t.equal(after, before, "an answer no rule doubts holds nothing")
				else
					t.equal(#after > #before, true, "a doubted answer is held")
				end
				w.waits[run] = #after > 0 and after or nil
				w.ids[run] = w.ids[run] or after[1]
			end,
		},
		-- A call a rule flags waits on the rules page, never in the inbox.
		flags_a_call = function(w, draw)
			local run = draw(g.sampled_from(RUNS))
			w.n += 1
			local r = run_on(w.store, run, 0.6)
			r:start({ input = "x" })
			t.equal(r:before_tool({ id = "c" .. w.n, name = "exec_command", args = { cmd = "rm -rf build" } }), nil)
		end,
		sends_back = function(w, draw)
			local items = items_of(w.store)
			t.assume(#items > 0)
			local item = draw(g.sampled_from(items))
			local action = item.actions[1]
			t.equal(action.label, "Send it back")
			local r = run_on(w.store, "viewer")
			r:action(action.action, action.args)
			-- Its run was told once, each rule that held it named.
			t.equal(#r.chats, 1)
			t.equal(r.chats[1].kind, "steer")
			t.equal(r.chats[1].run, item.run)
			for _, key in ipairs(w.waits[item.run]) do
				t.equal(w.store[key], nil, "what waited of the run is off the queue")
			end
			w.waits[item.run], w.ids[item.run] = nil, nil
		end,
		lets_through = function(w, draw)
			local items = items_of(w.store)
			t.assume(#items > 0)
			local item = draw(g.sampled_from(items))
			local action = item.actions[2]
			t.equal(action.label, "Let it through")
			local r = run_on(w.store, "viewer")
			r:action(action.action, action.args)
			t.equal(#r.chats, 0, "nothing is said to the run")
			w.waits[item.run], w.ids[item.run] = nil, nil
		end,
		-- An answer given twice, or to what waits no more, changes nothing.
		answers_again = function(w, draw)
			local before = json.encode(items_of(w.store))
			local r = run_on(w.store, "viewer")
			r:action(draw(g.sampled_from({ "send_back", "fine" })), { ids = { "review/999999999", "constitution", 4 } })
			t.equal(#r.chats, 0)
			t.equal(json.encode(items_of(w.store)), before)
			t.equal(w.store.constitution ~= nil, true, "an id that is not the queue's deletes nothing")
		end,
	},
	invariant = function(w)
		local items = items_of(w.store)
		local seen, runs = {}, 0
		for _, item in ipairs(items) do
			t.equal(seen[item.id], nil, "an id is one item's")
			seen[item.id] = true
			runs += 1
			local waits = w.waits[item.run]
			t.equal(waits ~= nil, true, "an item is of a run with an answer held")
			t.equal(item.id, w.ids[item.run], "the id stays while it waits")
			t.equal(item.actions[1].args.ids, waits)
			t.equal(item.actions[2].args.ids, waits)
			t.equal(item.icon, "shield")
			t.equal(item.title, "Constitution")
			t.equal(item.prompt, "This final answer is held")
			t.ends_with(item.line, " a final answer")
			t.equal(item.open, { label = "All rules", page = "rules" })
		end
		t.equal(runs, heiko.values.count(w.waits), "one item a run with an answer held")
	end,
}, { cases = 50 })

t.case("the demo's held answer is the item the board draws", function()
	local store = { constitution = constitution({ R6 }, 0) }
	answers(store, "retry-after", 0.91, "Done. retry-after now overrides the backoff.")
	t.equal(items_of(store), {
		{
			id = "review/000000001",
			icon = "shield",
			title = "Constitution",
			line = "Rule R6 holds a final answer",
			run = "retry-after",
			detail = heiko.ui.stack({
				heiko.ui.card({ heiko.ui.row({ heiko.ui.mono("R6"), heiko.ui.text(R6) }) }),
				heiko.ui.text("Done. retry-after now overrides the backoff."),
			}),
			prompt = "This final answer is held",
			actions = {
				{
					label = "Send it back",
					action = "send_back",
					args = { ids = { "review/000000001" } },
					primary = true,
					said = "You sent it back",
				},
				{ label = "Let it through", action = "fine", args = { ids = { "review/000000001" } }, said = "You let it through" },
			},
			open = { label = "All rules", page = "rules" },
		},
	})
end)

t.case("sending it back tells the run its rules, and the page lists it as sent back", function()
	local store = { constitution = constitution({ R6, R7 }, 0) }
	answers(store, "r1", 0.6, "Done.")
	local item = items_of(store)[1]
	t.equal(item.line, "Rules R6 and R7 hold a final answer")
	local r = run_on(store, "viewer")
	r:action("send_back", item.actions[1].args)
	t.equal(r.chats, {
		{
			kind = "steer",
			run = "r1",
			text = 'Your answer breaks rule R6 ("' .. R6 .. '"). Revise it so it follows the rule, then answer again.\n'
				.. 'Your answer breaks rule R7 ("' .. R7 .. '"). Revise it so it follows the rule, then answer again.',
		},
	})
	t.equal(items_of(store), {})
	t.equal(#store.handled, 2)
	t.equal(store.handled[1].what, "sent_back")
	t.equal(t.ui.has_text(r:page("rules", {}), "sent back"), true)
end)

t.case("letting it through says nothing to the run, and the page lists it as fine", function()
	local store = { constitution = constitution({ R6 }, 0) }
	answers(store, "r1", 0.6, "Done.")
	local r = run_on(store, "viewer")
	r:action("fine", items_of(store)[1].actions[2].args)
	t.equal(r.chats, {})
	t.equal(items_of(store), {})
	t.equal(store.handled[1].what, "fine")
end)

t.case("a run that takes no message keeps its answer waiting", function()
	local store = { constitution = constitution({ R6 }, 0) }
	answers(store, "r1", 0.6, "Done.")
	local before = items_of(store)
	local r = run_on(store, "viewer", nil, function()
		error("the chat is gone", 0)
	end)
	local why = t.errors(function()
		r:action("send_back", before[1].actions[1].args)
	end, "Could not send the answer back")
	t.contains(why, "the chat is gone")
	t.equal(items_of(store), before)
end)

t.case("an answer the rules sent back on their own, and a flagged call, are no item", function()
	local store = { constitution = constitution({ R6 }, 3) }
	-- Past its block mark with holds left: it goes back, nothing waits.
	t.equal(answers(store, "r1", 0.95, "Done.") ~= nil, true)
	t.equal(items_of(store), {})
	local r = run_on(store, "r1", 0.6)
	r:start({ input = "x" })
	r:before_tool({ id = "c1", name = "exec_command", args = { cmd = "rm -rf build" } })
	local data = run_on(store, "viewer"):project_data()
	t.equal(data.waiting, 1, "the call waits on the rules page")
	t.equal(data.inbox, {})
end)

t.case("a later answer of the same run joins its item, under the same id", function()
	local store = { constitution = constitution({ R6 }, 0) }
	answers(store, "r1", 0.6, "Done.")
	local first = items_of(store)[1]
	answers(store, "r1", 0.6, "Done again.")
	local items = items_of(store)
	t.equal(#items, 1)
	t.equal(items[1].id, first.id)
	t.equal(items[1].line, "Rule R6 holds a final answer")
	t.equal(items[1].actions[1].args.ids, { "review/000000001", "review/000000002" })
	t.equal(t.ui.has_text(items[1].detail, "Done again."), true, "it shows the newest answer")
	-- Answered, a new hold of the run waits under a new id.
	run_on(store, "viewer"):action("fine", items[1].actions[2].args)
	answers(store, "r1", 0.6, "Done once more.")
	t.equal(items_of(store)[1].id, "review/000000003")
end)

-- Found by the machine: an id that is not the review queue's read
-- another of the store's keys as a held answer.
t.case("an id that is not the queue's sends nothing back and removes nothing", function()
	local store = { constitution = constitution({ R6 }, 0) }
	local r = run_on(store, "viewer")
	for _, action in ipairs({ "send_back", "fine" }) do
		r:action(action, { ids = { "constitution", "handled", "review/999999999", 4 } })
		r:action(action, { id = "constitution" })
		r:action(action, {})
	end
	t.equal(r.chats, {})
	t.equal(store.constitution, constitution({ R6 }, 0))
	t.equal(store.handled, nil)
end)

t.case("a rule removed since still names itself on its item", function()
	local store = { constitution = constitution({ R6 }, 0) }
	answers(store, "r1", 0.6, "Done.")
	store.constitution = constitution({}, 0)
	local item = items_of(store)[1]
	t.equal(item.line, "Rule R6 holds a final answer")
	t.equal(t.ui.has_text(item.detail, "This rule was removed."), true)
	local r = run_on(store, "viewer")
	r:action("send_back", item.actions[1].args)
	t.equal(r.chats[1].text, "Your answer breaks rule R6. Revise it so it follows the rule, then answer again.")
end)

-- Any queue: an item a run, whatever the rules and the answers say.
t.property("any review queue gives one item a run with an answer held", function(draw)
	local waiting = {}
	local n = draw(g.integers({ min = 0, max = 8 }))
	local runs = {}
	for at = 1, n do
		local run = draw(g.sampled_from(RUNS))
		local call = draw(g.booleans())
		table.insert(waiting, {
			id = string.format("review/%09d", at),
			run = run,
			tool = call and "exec_command" or nil,
			shown = draw(g.text({ max = 40 })),
			rule = draw(g.sampled_from({ "R6", "R7", "R9" })),
			score = 0.5,
			title = "x",
		})
		if not call then
			runs[run] = true
		end
	end
	local items = inbox.items(waiting, draw(g.booleans()) and constitution({ R6, R7 }, 0) or nil)
	t.equal(#items, heiko.values.count(runs))
	for _, item in ipairs(items) do
		t.equal(runs[item.run], true)
		runs[item.run] = nil
	end
end)

local SIZES = { "desktop", "phone" }

t.screen("a held answer's detail lays out cleanly on the desktop and a phone", function(app)
	local long = string.rep("The answer goes on about what it changed and why, without naming one test. ", 12)
	local stores = {
		{ { R6 }, "Done. retry-after now overrides the backoff." },
		{ { R6, R7 }, long },
		{ { R6 }, "" },
	}
	for _, size in ipairs(SIZES) do
		app[size](app)
		for _, case in ipairs(stores) do
			local store = { constitution = constitution(case[1], 0) }
			answers(store, "r1", 0.6, case[2])
			local item = items_of(store)[1]
			app:render_tree(item.detail)
			app:assert_layout_clean()
		end
	end
end)
