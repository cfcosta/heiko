-- heiko-ask in a run: a call asks and waits on its form, the panel takes
-- what the person picks, writes and notes, Send gives the call its
-- answers and the model reads them with their notes; declining tells
-- the model to go on; questions asked wrongly come back with why; a
-- sub-agent has no one to ask; a run that ends, or goes on from a
-- history that left a call waiting, closes it; and the view shows the
-- first call still waiting.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local ask = require("ask")

local function questions()
	return {
		questions = {
			{
				question = "How should the ask tool wait for your answer?",
				header = "Waiting",
				options = {
					{ label = "Hold the call open (Recommended)", description = "Block until the answer comes." },
					{ label = "End the turn", description = "Stop, and read the answer as the next message." },
				},
			},
			{
				question = "Where else should a waiting question show?",
				header = "Surfaces",
				multi_select = true,
				options = {
					{ label = "Run list badge", description = "A dot on the run." },
					{ label = "Notification", description = "When the window is away." },
					{ label = "Parent run", description = "For child runs." },
				},
			},
		},
	}
end

local function answered()
	return {
		{ picked = { "Hold the call open (Recommended)" }, note = "Cancel must drop the sender too." },
		{ picked = { "Run list badge", "Parent run" }, other = "the tray icon" },
	}
end

t.case("the call waits on its form, and the model reads the answers with their notes", function()
	local run = t.run({ id = "r1" })
	local pending = run:begin_tool("ask", questions(), "call_1")
	-- The host waits on the form, each question taking the person's own.
	t.equal(pending.waits.op, "ask")
	local form = pending.waits.args
	t.equal(#form.questions, 2)
	t.equal(form.questions[1].other, true)
	t.equal(form.questions[2].multi_select, true)
	t.equal(form.questions[1].options[2].label, "End the turn")
	t.equal(run.state.calls[1].call, "call_1")
	-- While it waits, the run says so, its ask stands under the call's
	-- row, which waits, and the composer takes the person's own answer.
	local view = run:view()
	t.equal(view.status.text, "2 questions waiting")
	t.equal(view.asks, "How should the ask tool wait for your answer?")
	t.equal(view.calls.call_1.body.piece, "keys")
	t.equal(view.calls.call_1.waits, true)
	t.equal(view.composer, nil, "the composer stays")
	t.equal(view.composer_answer, { placeholder = "Or answer in your own words", action = "own" })
	-- The answers reach the call: the model reads them.
	local text, data = pending:answer({ answers = answered() })
	t.equal(
		text,
		'The person answered:\n"How should the ask tool wait for your answer?" = "Hold the call open (Recommended)"\n  note: Cancel must drop the sender too.\n"Where else should a waiting question show?" = "Run list badge, Parent run, the tray icon"'
	)
	t.equal(run.state.calls[1].reply, { answers = answered() })
	-- Its step names the questions and counts the answers.
	t.equal(run:step("ask", questions(), data), {
		subject = "Waiting · Surfaces",
		receipt = { heiko.ui.receipt.count(2, "answer") },
	})
	-- Nothing waits once answered.
	local after = run:view()
	t.equal(after.composer_answer, nil)
	t.equal(after.calls.call_1.waits, nil)
	t.equal(after.status, nil)
	t.equal(after.asks, nil)
end)

t.case("declining tells the model to go on", function()
	local run = t.run({})
	local pending = run:begin_tool("ask", questions())
	local text, data = pending:answer({ declined = true })
	t.equal(string.sub(text, 1, #"The person declined to answer.") == "The person declined to answer.", true)
	t.equal(run:step("ask", questions(), data).receipt, { heiko.ui.receipt.stamp("declined", "warn") })
	t.equal(run.state.calls[1].reply, { declined = true })
end)

t.case("questions asked wrongly come back with why, and nothing waits", function()
	local wrong = questions()
	wrong.questions[1].options[2].label = "Other"
	local run = t.run({})
	local ok, why = pcall(function()
		return run:tool("ask", wrong)
	end)
	t.equal(ok, false)
	t.equal(string.find(why, '"Other"', 1, true) ~= nil, true, why)
	t.equal(run.state.calls, nil)
	-- Ones that do not read as questions say what is missing.
	local _, missing = pcall(function()
		return run:tool("ask", { questions = { { question = "Which?", options = {} } } })
	end)
	t.equal(missing, "questions[0]: `header` is not a string")
end)

t.case("a sub-agent has no one to ask, and every other run does", function()
	for _, kind in ipairs({ "main", "chat", "sub_agent" }) do
		local run = t.run({ kind = kind })
		local ok, answer = pcall(function()
			return run:tool("ask", { questions = {} })
		end)
		t.equal(ok, false)
		t.equal(answer == ask.NO_ONE_TO_ASK, kind == "sub_agent", kind)
	end
end)

t.case("a run that ends, cancelled or not, closes the call that waits", function()
	local run = t.run({})
	run:begin_tool("ask", questions())
	run:run_end({ stop = "Cancelled", turns = 1, cost = 0, text = "" })
	t.equal(run.state.calls[1].closed, true)
	t.equal(run:view().composer_answer, nil)
	-- Its card shows what it asked, waiting for no one.
	local body = run:view().calls.call_1.body
	t.equal(#body.children, 1)
end)

t.case("a run that goes on closes what its history left waiting", function()
	local run = t.run({ state = { calls = { { call = "call_9", ask = questions() } } } })
	t.equal(run:view().asks, questions().questions[1].question)
	run:start({ input = "go on" })
	t.equal(run.state.calls[1].closed, true)
	t.equal(run:view().asks, nil)
end)

t.case("only the model calls ask, with the limits the check holds", function()
	local plugin = t.load()
	local tool = plugin.tools.ask
	t.equal(tool.model_only, true)
	local schema = tool.parameters.properties.questions
	t.equal({ schema.minItems, schema.maxItems }, { 1, ask.MAX_QUESTIONS })
	local question = schema.items.properties
	t.equal({ question.header.minLength, question.header.maxLength }, { 1, ask.MAX_HEADER })
	t.equal({ question.options.minItems, question.options.maxItems }, { ask.MIN_CHOICES, ask.MAX_CHOICES })
end)

-- The waiting call's draft, as the run keeps it.
local function draft_of(run)
	return run.state.calls[1].draft
end

local function key(run, name, field)
	return run:action("key", { key = name, field = field == true })
end

t.case("the ask takes the keys, and Send gives the call what was picked, written and noted", function()
	local asked = questions()
	asked.questions[1].options[1].preview = "select! { a = rx => a }"
	asked.questions[1].options[2].preview = "stop_run()"
	local run = t.run({ id = "r1", live = true })
	run:begin_tool("ask", asked, "call_ask")
	t.equal(run.state.calls[1].focus.panel, 1, "the ask takes the keys as it appears")
	-- `2` picks the second choice and goes on; on the checklist `1` and
	-- `3` toggle, and `n` opens the note, which takes text and closes.
	t.equal(key(run, "2"), nil)
	t.equal(draft_of(run).tab, 1)
	key(run, "1")
	key(run, "3")
	key(run, "n")
	t.equal(draft_of(run).note_open, true)
	t.equal(run.state.calls[1].focus.note, 1, "the note's field takes the keys")
	run:action("note-done", { text = "only for long waits" })
	t.equal(draft_of(run).note_open, false)
	t.equal(run.state.calls[1].focus.panel, 2, "back on the ask")
	-- Right is the review, and Enter sends, leaving the state as it is.
	key(run, "right")
	local before = heiko.values.copy(run.state)
	key(run, "enter")
	t.equal(run.state, before, "sending changes nothing")
	t.equal(run.answers[1], {
		call = "call_ask",
		answers = {
			{ picked = { "End the turn" } },
			{ picked = { "Run list badge", "Parent run" }, note = "only for long waits" },
		},
		declined = false,
	})
end)

t.case("the composer's words answer the question in view and go on, and Esc gives the keys back", function()
	local run = t.run({ live = true })
	run:begin_tool("ask", questions())
	-- No digit past the choices: the person's own answer is written.
	key(run, "3")
	t.equal(draft_of(run).tab, 0)
	t.equal(draft_of(run).other_on[1], false)
	-- Blank words answer nothing.
	run:action("own", { text = "   " })
	t.equal(draft_of(run).tab, 0)
	run:action("own", { text = "  ask me later  " })
	t.equal(draft_of(run).tab, 1, "written, the question goes on")
	t.equal(run:view().calls.call_1.body.children[1].text, "Where else should a waiting question show?")
	-- Esc in the note: back to the ask.
	key(run, "n")
	key(run, "escape", true)
	t.equal(draft_of(run).note_open, false)
	t.equal(run.state.calls[1].focus.panel, 2)
	-- A checklist's own answer goes with its choices, and on to the review,
	-- where the composer takes nothing.
	run:action("choose", { row = 1 })
	run:action("own", { text = "the tray icon" })
	t.equal(draft_of(run).tab, 2)
	t.equal(run:view().composer_answer, nil, "the review asks nothing of the composer")
	run:action("send", {})
	t.equal(run.answers[1].answers, {
		{ picked = {}, other = "ask me later" },
		{ picked = { "Notification" }, other = "the tray icon" },
	})
	-- Not ready, Send sends nothing.
	local fresh = t.run({})
	fresh:begin_tool("ask", questions())
	t.equal(fresh:action("send", {}), nil)
	t.equal(#fresh.answers, 0)
	fresh:action("decline", {})
	t.equal(fresh.answers[1], { call = "call_1", declined = true })
end)

-- One question, as the board `inbox-ask` draws it.
local function lone(multi)
	return {
		questions = {
			{
				question = "hooks.rs and plugins.md disagree on two hooks. Which should the reference follow?",
				header = "Hooks",
				multi_select = multi,
				options = {
					{ label = "hooks.rs", description = "What the code does." },
					{ label = "plugins.md", description = "What the docs promised." },
				},
			},
		},
	}
end

t.case("a lone question is answered by its answer: a click, a digit, or the composer's words", function()
	for _, how in ipairs({ "click", "digit", "own" }) do
		local run = t.run({ live = true })
		run:begin_tool("ask", lone(false), "c1")
		if how == "click" then
			run:action("choose", { row = 1 })
		elseif how == "digit" then
			key(run, "2")
		else
			run:action("own", { text = "Neither: ask the maintainers" })
		end
		local answer = how == "own" and { picked = {}, other = "Neither: ask the maintainers" }
			or { picked = { "plugins.md" } }
		t.equal(run.answers[1], { call = "c1", answers = { answer }, declined = false }, how)
	end
	-- A note written first goes with the answer.
	local noted = t.run({ live = true })
	noted:begin_tool("ask", lone(false), "c1")
	noted:action("note-open", {})
	noted:action("note-done", { text = "the code is newer" })
	noted:action("choose", { row = 0 })
	t.equal(noted.answers[1].answers, { { picked = { "hooks.rs" }, note = "the code is newer" } })
	-- A lone checklist sends with Send once it holds an answer, and
	-- never shows a review.
	local checks = t.run({ live = true })
	checks:begin_tool("ask", lone(true), "c1")
	checks:action("next", {})
	t.equal(#checks.answers, 0)
	t.equal(draft_of(checks).tab, 0, "no review for one question")
	checks:action("choose", { row = 0 })
	checks:action("choose", { row = 1 })
	checks:action("next", {})
	t.equal(checks.answers[1].answers, { { picked = { "hooks.rs", "plugins.md" } } })
end)

-- Shrunk from "picking, going on and back, ... keep the ask whole": a
-- lone question's answer went on to its review before it was sent, so
-- an answer the host refused left a review no lone question has.
t.case("sending a lone question's answer leaves the question in view", function()
	local run = t.run({ live = true })
	run:begin_tool("ask", lone(false), "c1")
	local before = heiko.values.copy(run.state)
	key(run, "1")
	t.equal(run.answers[1].answers, { { picked = { "hooks.rs" } } })
	t.equal(run.state, before, "sending changes nothing")
	t.equal(draft_of(run).tab, 0)
end)

-- heiko-ui's `a_late_key_does_not_take_back_the_answers`, shrunk: a lone
-- question answered on its pick, then an Enter from the state the device
-- had before the run took the answers, which reached the host once the
-- next call asked and answered that one with its first choice.
t.case("a key from a device behind does nothing to the call that came after", function()
	local run = t.run({ live = true })
	local first = run:begin_tool("ask", lone(false), "c1")
	local behind = heiko.values.copy(run.state)
	key(run, "1")
	t.equal(run.answers[1], { call = "c1", answers = { { picked = { "hooks.rs" } } }, declined = false })
	first:answer({ answers = run.answers[1].answers })
	run:begin_tool("ask", lone(false), "c2")
	local before = heiko.values.copy(run.state)
	-- Every action from the device behind, each meant for c1.
	local late = {
		{ "key", { key = "enter", field = false } },
		{ "key", { key = "2", field = false } },
		{ "key", { key = "n", field = false } },
		{ "choose", { row = 1 } },
		{ "own", { text = "mine" } },
		{ "note-open", {} },
		{ "note-done", { text = "late" } },
		{ "go", { to = 0 } },
		{ "next", {} },
		{ "send", {} },
		{ "decline", {} },
	}
	for _, each in ipairs(late) do
		t.equal(run:action(each[1], each[2], behind), nil, each[1])
		t.equal(run.state, before, each[1])
		t.equal(#run.answers, 1, each[1])
	end
	-- A device that showed no call waiting acts on none either.
	run:action("key", { key = "1" }, { calls = { run.state.calls[1] } })
	t.equal(#run.answers, 1)
	-- The device that has c2 answers it.
	key(run, "2")
	t.equal(run.answers[2], { call = "c2", answers = { { picked = { "plugins.md" } } }, declined = false })
end)

-- The pieces of an ask's foot, by label.
local function labels(row)
	local out = {}
	for _, piece in ipairs(row.children) do
		table.insert(out, piece.label or piece.text or piece.piece)
	end
	return out
end

t.case("the ask draws the question, its choices as buttons, its foot, and the review", function()
	local asked = questions()
	asked.questions[1].options[1].preview = "select! { a = rx => a }"
	local run = t.run({ id = "r1" })
	run:begin_tool("ask", asked, "c1")
	local tree = run:view().calls.c1.body
	t.equal(tree.id, "ask-panel")
	t.equal(tree.through, { "escape" })
	local card = tree.children[1]
	t.equal(card.piece, "ask")
	t.equal(card.text, "How should the ask tool wait for your answer?")
	-- The recommended choice leads, its word dropped: the primary button
	-- says it; the rest are plain. All are large: a finger's on a phone.
	local first, second = card.answers[1], card.answers[2]
	t.equal({ first.label, first.kind, first.size, first.action }, { "Hold the call open", "primary", "large", "choose" })
	t.equal(first.args, { row = 0 })
	t.equal({ second.label, second.kind }, { "End the turn", "plain" })
	-- What the choice in focus means, a quiet line; its preview.
	t.equal(card.children[1], heiko.ui.toned("Hold the call open: Block until the answer comes.", "neutral"))
	t.equal(card.children[2].text, "select! { a = rx => a }")
	-- The foot: which question of how many, then words in sentence case,
	-- and the way on.
	local foot = card.children[#card.children]
	t.equal(labels(foot), { "1 of 2", "Add a note", "Decline", "Cancel the run", "spacer", "Next" })
	t.equal(foot.children[1], heiko.ui.num("1 of 2"))
	t.equal(foot.children[4].action, "heiko.cancel")
	t.equal(foot.children[6].kind, "primary")
	-- Moving the focus moves the line; picking makes the choice primary.
	key(run, "down")
	card = run:view().calls.c1.body.children[1]
	t.equal(card.children[1].text, "End the turn: Stop, and read the answer as the next message.")
	t.equal(card.answers[1].kind, "primary", "nothing picked: the lead stays")
	-- The second question: a checklist, Back and Next.
	run:action("go", { to = 1 })
	run:action("choose", { row = 2 })
	card = run:view().calls.c1.body.children[1]
	t.equal(card.answers[3].kind, "primary")
	t.equal(card.answers[1].kind, "plain")
	t.equal(labels(card.children[#card.children]), { "2 of 2", "Add a note", "Decline", "Cancel the run", "spacer", "Back", "Next" })
	-- Own words and a note show under the choices.
	run:action("own", { text = "the tray icon" })
	run:action("go", { to = 1 })
	run:action("note-done", { text = "only when away" })
	card = run:view().calls.c1.body.children[1]
	local own = card.children[#card.children - 2]
	t.equal(labels(own), { "Your answer", "the tray icon", "Remove" })
	t.equal(labels(card.children[#card.children - 1]), { "Note", "only when away" })
	t.equal(labels(card.children[#card.children])[2], "Edit the note")
	-- The review: each answer, or that there is none, with a way back.
	run:action("go", { to = 2 })
	local review = run:view().calls.c1.body.children[1]
	t.equal(review.text, "Send these answers?")
	t.equal({ review.answers[1].label, review.answers[1].kind }, { "Send answers", "plain" })
	t.equal(review.children[1].rows[1][2].text, "Not answered")
	t.equal(review.children[1].rows[2][2].text, "Parent run, the tray icon")
	t.equal(labels(review.children[2]), { "1 of 2 answered", "Decline", "Cancel the run", "spacer", "Back" })
	run:action("go", { to = 0 })
	key(run, "1")
	t.equal(draft_of(run).tab, 1, "a one-answer question goes on")
	run:action("go", { to = 2 })
	t.equal(run:view().calls.c1.body.children[1].answers[1].kind, "primary", "ready, Send answers leads")
end)

t.case("the card shows each answer with its note", function()
	local run = t.run({})
	local pending = run:begin_tool("ask", questions())
	-- A call waiting behind another says it waits.
	run:begin_tool("ask", lone(false), "call_2")
	t.equal(run:view().calls.call_2.body.children[2], heiko.ui.status("ask", nil, "waiting for you"))
	pending:answer({ answers = answered() })
	local body = run:view().calls.call_1.body
	local rows = body.children[1].rows
	t.equal(rows[1][1].text, "Waiting")
	t.equal(rows[1][2].children[1].text, "**Hold the call open (Recommended)**")
	t.equal(rows[1][2].children[2].children[2].text, "Cancel must drop the sender too.")
	t.equal(rows[2][2].children[1].text, "**Run list badge, Parent run, the tray icon**")
	t.equal(#body.children, 1)
	t.equal(run:view().calls.call_2.body.piece, "keys", "the next call's ask stands")
	local declined = t.run({})
	local pending_dec = declined:begin_tool("ask", questions())
	pending_dec:answer({ declined = true })
	local said = declined:view().calls.call_1.body
	t.equal(said.children[2].text, "declined")
end)

-- Over any calls that ask, answers and closes, the view shows the first
-- call, in the order they asked, still waiting; and it says so.
-- The first call still waiting in `state`, by id.
local function first_waiting(state)
	for _, call in ipairs(state.calls or {}) do
		if call.reply == nil and not call.closed then
			return call.call
		end
	end
	return nil
end

-- What a device behind may send, as `run:action`'s name and args.
local LATE = {
	{ "key", { key = "enter", field = false } },
	{ "key", { key = "1", field = false } },
	{ "choose", { row = 0 } },
	{ "own", { text = "mine" } },
	{ "note-done", { text = "late" } },
	{ "next", {} },
	{ "send", {} },
	{ "decline", {} },
}

-- Over any calls that ask, answers and closes, and actions from devices
-- that saw the run at some earlier point, the view shows the first call
-- still waiting; and an action from a device that showed another call
-- waiting, or none, changes nothing and answers nothing.
t.machine("the view shows the first call still waiting", {
	init = function()
		return { run = t.run({ id = "r1", live = true }), calls = {}, n = 0, seen = {} }
	end,
	rules = {
		-- A device folds the run as it stands now.
		look = function(m)
			table.insert(m.seen, heiko.values.copy(m.run.state))
		end,
		-- A device sends an action from what it last folded.
		late = function(m, draw)
			t.assume(#m.seen > 0)
			local seen = m.seen[draw(g.integers({ min = 1, max = #m.seen }))]
			local action = LATE[draw(g.integers({ min = 1, max = #LATE }))]
			local before = heiko.values.copy(m.run.state)
			local sent = #m.run.answers
			local now = first_waiting(m.run.state)
			m.run:action(action[1], heiko.values.copy(action[2]), seen)
			if now == nil or first_waiting(seen) ~= now then
				t.equal(m.run.state, before, "a device behind changes nothing")
				t.equal(#m.run.answers, sent, "a device behind answers nothing")
				return
			end
			-- Meant for the call that asks: what it answered, the call takes.
			local answered = m.run.answers[sent + 1]
			if answered == nil then
				return
			end
			t.equal(answered.call, now)
			for _, call in ipairs(m.calls) do
				if call.id == now then
					call.pending:answer(answered.declined and { declined = true } or { answers = answered.answers })
					call.waits = false
				end
			end
		end,
		ask = function(m)
			m.n += 1
			local id = "call_" .. m.n
			local pending = m.run:begin_tool("ask", questions(), id)
			table.insert(m.calls, { id = id, pending = pending, waits = true })
		end,
		answer = function(m, draw)
			local open = {}
			for _, call in ipairs(m.calls) do
				if call.waits and not call.pending.done then
					table.insert(open, call)
				end
			end
			t.assume(#open > 0)
			local call = open[draw(g.integers({ min = 1, max = #open }))]
			local declined = draw(g.booleans())
			if declined then
				call.pending:answer({ declined = true })
			else
				call.pending:answer({ answers = answered() })
			end
			call.waits = false
		end,
		ends = function(m)
			m.run:run_end({ stop = "Stop", turns = 1, cost = 0, text = "" })
			for _, call in ipairs(m.calls) do
				call.waits = false
			end
		end,
	},
	invariant = function(m)
		local first = nil
		for _, call in ipairs(m.calls) do
			if call.waits then
				first = call.id
				break
			end
		end
		local view = m.run:view()
		-- A device's keys may have taken the first call to its review,
		-- where the composer takes nothing.
		local reviewing = false
		for _, call in ipairs(m.run.state.calls or {}) do
			if call.call == first and call.draft ~= nil then
				reviewing = ask.reviewing(call.ask, call.draft)
			end
		end
		t.equal(view.composer_answer ~= nil, first ~= nil and not reviewing, "the composer answers a question in view")
		t.equal(view.asks ~= nil, first ~= nil, "asks while one waits")
		for _, call in ipairs(m.calls) do
			local drawn = view.calls[call.id]
			t.equal(drawn ~= nil, true, "every call has its card")
			-- The ask stands under the first call waiting, alone.
			t.equal(drawn.body.piece == "keys", call.id == first, call.id)
			t.equal(drawn.waits == true, call.id == first, call.id)
		end
	end,
})

-- Interleaving panel interactions (choose, go, note, other, send, decline)
-- with start and run_end keeps view() consistent and never leaves a closed
-- or answered call waiting.
t.hooks("interleaved panel actions and lifecycle hooks keep view consistent", {
	run = {
		id = "r1",
		state = {
			calls = {
				{ call = "call_1", ask = questions() },
			},
		},
	},
	hooks = {
		choose = {
			weight = 3,
			run = function(r, draw)
				r:action("choose", { row = draw(g.integers({ min = 0, max = 2 })) })
			end,
		},
		go = {
			weight = 2,
			run = function(r, draw)
				r:action("go", { to = draw(g.integers({ min = 0, max = 1 })) })
			end,
		},
		other = {
			weight = 2,
			run = function(r, draw)
				r:action("own", { text = draw(g.sampled_from({ "", "custom" })) })
			end,
		},
		note = {
			weight = 1,
			run = function(r, draw)
				r:action("note-done", { text = draw(g.sampled_from({ "", "extra detail" })) })
			end,
		},
		send = {
			weight = 2,
			run = function(r)
				r:action("send", {})
			end,
		},
		decline = {
			weight = 2,
			run = function(r)
				r:action("decline", {})
			end,
		},
		close = {
			weight = 1,
			run = function(r, draw)
				if draw(g.booleans()) then
					r:run_end({ stop = "Cancelled", turns = 1, cost = 0, text = "" })
				else
					r:start({ input = "continue" })
				end
			end,
		},
	},
	invariant = function(world)
		local r = world.run
		local has_waiting = false
		for _, call in ipairs(r.state.calls or {}) do
			if call.reply == nil and not call.closed then
				has_waiting = true
			end
		end
		local view = r:view()
		t.equal(view.composer, nil, "the composer stays")
		local asking = false
		for _, call in pairs(view.calls or {}) do
			asking = asking or call.waits == true
		end
		t.equal(asking, has_waiting, "an ask iff a call waits")
		t.equal(view.asks ~= nil, has_waiting, "asks iff a call waits")
		t.equal(view.status ~= nil, has_waiting, "status iff a call waits")
	end,
}, { cases = 40 })

-- Each rule, then what the host does with the answers it gave: the call
-- takes them and stops waiting.
local function settled(rules)
	local out = {}
	for name, rule in pairs(rules) do
		out[name] = function(m, draw)
			rule(m, draw)
			local answered = m.run.answers[1]
			if answered ~= nil and not m.pending.done then
				m.pending:answer(answered.declined and { declined = true } or { answers = answered.answers })
			end
		end
	end
	return out
end

-- Over picks, the composer's words, Next, Back, Send, Decline and
-- cancelling the run, of one question or several: the question in view
-- stays on a question or the review, a lone question never shows a
-- review, the composer answers only while a question is in view, and
-- the call is answered at most once, with answers that fit.
t.machine("picking, going on and back, sending, declining and cancelling keep the ask whole", {
	init = function(draw)
		local asked = draw(g.booleans()) and questions() or { questions = { questions().questions[draw(g.integers({ min = 1, max = 2 }))] } }
		local run = t.run({ id = "r1", live = true })
		local pending = run:begin_tool("ask", asked, "c1")
		return { run = run, asked = asked, pending = pending, ended = false }
	end,
	rules = settled({
		pick = function(m, draw)
			m.run:action("choose", { row = draw(g.integers({ min = 0, max = 3 })) })
		end,
		digit = function(m, draw)
			m.run:action("key", { key = tostring(draw(g.integers({ min = 1, max = 9 }))) })
		end,
		own = function(m, draw)
			m.run:action("own", { text = draw(g.sampled_from({ "", "mine", "  spaced  " })) })
		end,
		next = function(m)
			m.run:action("next", {})
		end,
		back = function(m)
			local draft = m.run.state.calls[1].draft
			m.run:action("go", { to = math.max(draft.tab - 1, 0) })
		end,
		send = function(m)
			m.run:action("send", {})
		end,
		decline = function(m)
			m.run:action("decline", {})
		end,
		cancel = function(m)
			m.run:run_end({ stop = "Cancelled", turns = 1, cost = 0, text = "" })
			m.ended = true
		end,
	}),
	invariant = function(m)
		local n = #m.asked.questions
		local call = m.run.state.calls[1]
		local draft = call.draft
		t.equal(draft.tab <= n, true, "on a question or the review")
		if n == 1 then
			t.equal(draft.tab, 0, "a lone question has no review")
		end
		t.equal(#m.run.answers <= 1, true, "answered at most once")
		local answered = m.run.answers[1]
		if answered ~= nil and not answered.declined then
			t.equal(ask.check_reply(m.asked, answered), nil, "answers that fit")
		end
		local view = m.run:view()
		local waiting = call.reply == nil and not call.closed
		t.equal(waiting, answered == nil and not m.ended, "it waits until answered or the run ends")
		local asking = waiting and draft.tab < n
		t.equal(view.composer_answer ~= nil, asking, "the composer answers a question in view")
		t.equal(view.calls.c1.body.piece == "keys", waiting, "the ask stands while it waits")
	end,
})
