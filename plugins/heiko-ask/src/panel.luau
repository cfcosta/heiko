-- What heiko-ask draws: the ask of the call that waits, in the feed under
-- its `ask` row (the board `inbox-ask`): the question in the body face,
-- its choices as buttons, the one to lead with primary, what the choice
-- in focus means under them, the note, and a foot with which question
-- of how many, Add a note, Decline, Cancel the run, and Back and Next;
-- the review of several questions; and the card of a call once
-- answered, declined or closed. The person's own answer is written in
-- the composer, which stays under the run.
--
-- The ask takes the keys when it first appears. With them: up and down
-- move between the choices, a digit picks one, Enter picks (and goes
-- on, where one answer is picked), Space toggles, left and right change
-- questions, and `n` opens the note of the question in view. In the
-- note, Esc goes back to the ask; Enter keeps the note.
local heiko = require("heiko")
local ui = heiko.ui
local ask = require("ask")

local panel = {}

-- The keys the ask takes while it has them.
panel.KEYS = { "up", "down", "left", "right", "enter", "space", "n", "1", "2", "3", "4", "5", "6", "7", "8", "9", "escape" }

-- What the composer says while it takes the person's own answer.
panel.OWN = "Or answer in your own words"

-- The input of the note to question `i` (from 0): the run's and the
-- call's, as two runs' calls may share an id.
function panel.note_input(run, call, i)
	return "ask-note-" .. run .. "-" .. call .. "-" .. i
end

local function small(label, kind, action, args)
	return ui.button(label, action, args or {}, kind, nil, "small")
end

-- A choice's label as its button says it: the primary button says what
-- "(Recommended)" did.
function panel.label(choice)
	local label = heiko.text.trim(choice.label)
	return string.match(label, "^(.-)%s*%(Recommended%)$") or label
end

-- The row a question leads with while nothing is picked: the choice it
-- recommends, else its first.
function panel.lead(question)
	for k, choice in ipairs(question.options) do
		if string.match(heiko.text.trim(choice.label), "%(Recommended%)$") then
			return k - 1
		end
	end
	return 0
end

-- The choices of question `i` (from 0) as buttons: those picked are the
-- primary ones; where one answer is picked and none is yet, the one it
-- leads with is.
local function answers(question, draft, i)
	local picked = draft.picked[i + 1]
	local lead = nil
	if not question.multi_select and #picked == 0 and not draft.other_on[i + 1] then
		lead = panel.lead(question)
	end
	local buttons = {}
	for k, choice in ipairs(question.options) do
		local on = heiko.values.contains(picked, k - 1) or lead == k - 1
		table.insert(buttons, ui.button(panel.label(choice), "choose", { row = k - 1 }, on and "primary" or "plain", nil, "large"))
	end
	return buttons
end

-- What goes under the choices of the question in view: what the choice
-- in focus means, and its preview where the choices have previews; the
-- person's own answer once written; the note, open or kept.
local function under(key, question, draft, focus, i)
	local pieces = {}
	local focused = question.options[draft.cursor[i + 1] + 1]
	if focused ~= nil and heiko.text.trim(focused.description) ~= "" then
		table.insert(pieces, ui.toned(panel.label(focused) .. ": " .. heiko.text.trim(focused.description), "neutral"))
	end
	local preview = focused and not question.multi_select and heiko.values.opt(focused.preview) or nil
	if preview ~= nil then
		table.insert(pieces, ui.code(nil, preview))
	end
	local written = heiko.text.trim(draft.other[i + 1])
	if draft.other_on[i + 1] and written ~= "" then
		local own = { ui.toned("Your answer", "neutral"), ui.text(written) }
		if question.multi_select then
			table.insert(own, small("Remove", "ghost", "choose", { row = #question.options }))
		end
		table.insert(pieces, ui.row(own))
	end
	if draft.note_open then
		table.insert(
			pieces,
			ui.input(panel.note_input(key.run, key.call, i), {
				placeholder = "A note for the agent",
				multiline = true,
				submit = "note-done",
				keep = true,
				focus = focus.note > 0 and focus.note or nil,
			})
		)
	elseif heiko.text.trim(draft.notes[i + 1]) ~= "" then
		table.insert(pieces, ui.row({ ui.toned("Note", "neutral"), ui.text(heiko.text.trim(draft.notes[i + 1])) }))
	end
	return pieces
end

-- The foot: which question of how many, what the ask can do from here,
-- and the way on at its end.
local function foot(questions, draft)
	local n = #questions.questions
	local reviewing = ask.reviewing(questions, draft)
	local row = {}
	if reviewing then
		table.insert(row, ui.num(ask.count(draft) .. " of " .. n .. " answered"))
	elseif n > 1 then
		table.insert(row, ui.num((draft.tab + 1) .. " of " .. n))
	end
	if not reviewing then
		local noted = heiko.text.trim(draft.notes[draft.tab + 1]) ~= ""
		table.insert(row, small(noted and "Edit the note" or "Add a note", "ghost", "note-open"))
	end
	table.insert(row, small("Decline", "ghost", "decline"))
	table.insert(row, small("Cancel the run", "ghost", "heiko.cancel"))
	local way = {}
	if draft.tab > 0 then
		table.insert(way, small("Back", "plain", "go", { to = draft.tab - 1 }))
	end
	if not reviewing and (n > 1 or questions.questions[1].multi_select) then
		table.insert(way, small(n > 1 and "Next" or "Send", "primary", "next"))
	end
	if #way > 0 then
		table.insert(row, ui.spacer())
		for _, button in ipairs(way) do
			table.insert(row, button)
		end
	end
	return ui.row(row)
end

-- Composes an ask panel card: question prompt, answer buttons, and any
-- follow-up pieces (focus description, preview, own answer, note, foot).
local function ask_card(question_text, answer_buttons, rest)
	local body = {
		ui.text(question_text),
		ui.row(answer_buttons),
	}
	for _, child in ipairs(rest or {}) do
		table.insert(body, child)
	end
	return ui.card(body)
end

-- The review of several questions: each header and its answer, with a
-- way back to it; Send answers leads once every one has one.
local function review(questions, draft)
	local rows = {}
	for i, question in ipairs(questions.questions) do
		local answered = ask.answered(draft, i - 1)
		table.insert(rows, {
			ui.toned(question.header, "neutral"),
			answered and ui.text(ask.answer_text(ask.answer(questions, draft, i - 1)))
				or ui.toned("Not answered", "warn"),
			small("Edit", "ghost", "go", { to = i - 1 }),
		})
	end
	return ask_card(
		"Send these answers?",
		{ ui.button("Send answers", "send", {}, ask.ready(draft) and "primary" or "plain", nil, "large") },
		{ ui.table({}, rows, { widths = { 1, 4, 1 } }), foot(questions, draft) }
	)
end

-- The ask of the call `key.call` of the run `key.run`, under its row in
-- the feed: a card holding the question in view or the review.
function panel.tree(key, questions, draft, focus)
	if ask.reviewing(questions, draft) then
		return review(questions, draft)
	end
	local i = draft.tab
	local question = questions.questions[i + 1]
	local rest = under(key, question, draft, focus, i)
	table.insert(rest, foot(questions, draft))
	return ask_card(question.question, answers(question, draft, i), rest)
end

-- The card's body of a call that asked: each question's header and its
-- answer, with the note under it; while it waits behind another call,
-- that it does; once declined, that it was.
function panel.card(questions, reply, waiting)
	local answers = reply and reply.answers or nil
	local rows = {}
	for i, question in ipairs(questions.questions) do
		local answer = answers and answers[i] or nil
		local said = {}
		if answer then
			table.insert(said, ui.rich("**" .. heiko.text.escape_rich(ask.answer_text(answer)) .. "**"))
		else
			table.insert(said, ui.toned(question.question, "neutral"))
		end
		local note = answer and heiko.values.opt(answer.note) or nil
		if note ~= nil then
			table.insert(said, ui.row({ ui.toned("note", "info", true), ui.toned(note, "neutral") }))
		end
		table.insert(rows, { ui.toned(question.header, "neutral"), ui.stack(said) })
	end
	local pieces = { ui.table({}, rows, { widths = { 1, 4 } }) }
	if waiting then
		table.insert(pieces, ui.status("ask", nil, "waiting for you"))
	end
	if reply and reply.declined then
		table.insert(pieces, ui.toned("declined", "neutral"))
	end
	return ui.stack(pieces)
end

return panel
