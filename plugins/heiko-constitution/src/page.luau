-- A project's rules page: what each rule reads, how strict it is
-- and what it did, the calls and answers that wait for a person, and
-- the editor that writes and tries a rule. The rule being written, what
-- trying it gave and a removal waiting to be confirmed are kept in the
-- project's store, as the rules are.
local heiko = require("heiko")
local ui = heiko.ui
local rules = require("rules")
local checks = require("checks")

local page = {}

-- The places the editor offers, with what each reads.
page.PLACES = {
	{ "exec_command.cmd", "the shell command" },
	{ "edit.newText", "each replacement" },
	{ "write.content", "the whole file" },
	{ "final answer", "sent back when broken" },
}

-- Thresholds by name, review then block. The editor offers these first.
page.PRESETS = {
	{ name = "lenient", label = "Lenient", review = 0.5, block = 0.9 },
	{ name = "balanced", label = "Balanced", review = 0.3, block = 0.8 },
	{ name = "strict", label = "Strict", review = 0.2, block = 0.6 },
}

-- How many past calls, and answers, a rule is tried on.
page.TRIAL_CALLS = 6
page.TRIAL_ANSWERS = 3

-- The most times the page lets one run's answer be sent back.
page.MAX_HOLDS = 10

-- The tabs' id: the rules, then what waits for review.
page.TABS = "rules-tabs"

-- A threshold to two places, so steps of 0.05 do not drift.
function page.round(value)
	return math.round(value * 100) / 100
end

function page.preset_named(name)
	for _, preset in ipairs(page.PRESETS) do
		if preset.name == name then
			return preset
		end
	end
	return nil
end

-- A rule being written: a new one, or `rule` as it is. `text` is the
-- rule as Enter kept it from its field.
function page.draft(rule)
	local balanced = page.preset_named("balanced")
	local places = array({})
	for _, place in ipairs(rule and rule.on or {}) do
		table.insert(places, place)
	end
	return {
		editing = rule and rule.id,
		text = rule and rule.text,
		places = places,
		review = rule and page.round(rule.review) or balanced.review,
		block = rule and page.round(rule.block) or balanced.block,
		tried_to_save = false,
	}
end

-- The preset the draft's thresholds are, if any.
function page.preset(draft)
	for _, preset in ipairs(page.PRESETS) do
		if math.abs(preset.review - draft.review) < 1e-6 and math.abs(preset.block - draft.block) < 1e-6 then
			return preset
		end
	end
	return nil
end

-- Picks or unpicks a place the rule applies.
function page.toggle_place(draft, place)
	local at = table.find(draft.places, place)
	if at then
		table.remove(draft.places, at)
	else
		table.insert(draft.places, place)
	end
end

-- Adds `typed`, if it names a field (`tool.field`): whether it did.
function page.add_place(draft, typed)
	local target = rules.target(typed)
	if target == nil then
		draft.bad_place = heiko.text.trim(typed)
		return false
	end
	draft.bad_place = nil
	local place = rules.label(target)
	if not table.find(draft.places, place) then
		table.insert(draft.places, place)
	end
	return true
end

-- Moves a threshold by `delta`, keeping review at most block.
function page.nudge(draft, mark, delta)
	if mark == "review" then
		draft.review = page.round(math.clamp(draft.review + delta, 0, draft.block))
	else
		draft.block = page.round(math.clamp(draft.block + delta, draft.review, 1))
	end
end

-- What keeps the draft from being saved, if anything.
function page.problem(draft)
	if heiko.text.trim(draft.text or "") == "" then
		return "Write the rule: one sentence, the way you would tell a person, then Enter."
	elseif #draft.places == 0 then
		return "Pick at least one place, or the decider has nothing to check."
	end
	return nil
end

-- The latest calls and answers the draft's places read, from `samples`
-- (`{ calls = { { tool, args } }, answers = { ... } }`, newest first).
function page.trial_samples(draft, samples)
	local tools, final = {}, false
	for _, place in ipairs(draft.places) do
		local target = rules.target(place)
		if target and target.final then
			final = true
		elseif target then
			tools[target.tool] = true
		end
	end
	local calls, answers = {}, {}
	for _, call in ipairs(samples.calls or {}) do
		if tools[call.tool] and #calls < page.TRIAL_CALLS then
			table.insert(calls, call)
		end
	end
	if final then
		for _, answer in ipairs(samples.answers or {}) do
			if #answers < page.TRIAL_ANSWERS then
				table.insert(answers, answer)
			end
		end
	end
	return calls, answers
end

-- Asks the decider what a rule being written makes of past `calls` and
-- `answers`, as a check would ask about each, one request each: the
-- trials, `{ tool, shown, score }`, and what the decider cost; else nil and
-- why. Nothing runs again; the decider sees only what a check would show it.
function page.try(draft, calls, answers)
	for _, place in ipairs(draft.places) do
		local target, why = rules.target(place)
		if target == nil then
			return nil, why
		end
	end
	local rule = { id = "new", text = heiko.text.trim(draft.text or ""), on = draft.places, review = draft.review, block = draft.block }
	local one = { rules = { rule } }
	local asks = {}
	for _, call in ipairs(calls) do
		local about = rules.for_call(one, call.tool, call.args)[1]
		if about then
			table.insert(asks, {
				tool = call.tool,
				shown = checks.shown(about.fields, about.names),
				request = checks.call_request(call.tool, { about }),
			})
		end
	end
	if #rules.for_final_answer(one) > 0 then
		for _, answer in ipairs(answers) do
			table.insert(asks, { shown = answer, request = checks.answer_request(answer, { rule }) })
		end
	end
	local batch = {}
	local qids = checks.question_ids(1)
	for _, ask in ipairs(asks) do
		table.insert(batch, { request = ask.request, ids = qids })
	end
	local results = heiko.decide.scores_all(batch)
	local trials, cost = array({}), 0
	for i, res in ipairs(results) do
		if res.scores == nil then
			return nil, res.error
		end
		cost += res.cost
		table.insert(trials, { tool = asks[i].tool, shown = asks[i].shown, score = res.scores[1] })
	end
	return trials, cost
end

local function button(label, action, args, kind)
	return ui.button(label, action, args or {}, kind or "plain")
end

-- How many bars a score's measure has.
local TICKS = 20

-- The bar a threshold marks, from 0: the last one under it, so 0.30 of
-- 20 bars is the sixth, as the constitution board draws it.
local function tick(value)
	return math.clamp(math.floor(value * TICKS + 0.5) - 1, 0, TICKS - 1)
end

-- Bars with the review and block thresholds marked on them, each named
-- under its bar unless `unnamed`, and `score` lit up to where it
-- reached, when there is one; `hot` when the score warns.
local function marks(review, block, score, hot, unnamed)
	local at_review, at_block = tick(review), tick(block)
	local labels = nil
	if not unnamed then
		labels = { { at = at_review, text = "review" }, { at = at_block, text = "block" } }
	end
	return ui.bars(score and math.floor(score * TICKS + 0.5) or 0, {
		total = TICKS,
		look = hot and "hot" or nil,
		marks = { at_review, at_block },
		labels = labels,
	})
end

-- The page's head: what the rules did over the project's runs, each
-- count after its state's icon, and the way to add a rule.
local function intro(totals)
	local held = 0
	for _, counts in pairs(totals.per_rule) do
		held += counts[3]
	end
	local counts = {}
	if totals.runs == 0 then
		table.insert(counts, ui.toned("Nothing checked yet.", "neutral"))
	else
		table.insert(counts, ui.num(heiko.count.plural(totals.runs, "run")))
		table.insert(counts, ui.num(totals.checked .. " checked"))
		for _, count in ipairs({
			{ totals.blocked, "blocked", "stopped" },
			{ totals.flagged, "flagged", "flagged" },
			{ held, "held", "held" },
			{ totals.failed, "not checked", "ask" },
		}) do
			if count[1] > 0 then
				table.insert(counts, ui.row({ ui.status(count[3]), ui.num(count[1] .. " " .. count[2]) }))
			end
		end
	end
	return ui.header("Constitution", { meta = counts, actions = { ui.button("Add a rule", "open", {}, "plain", "plus") } })
end

-- Rules that cannot be read from the store: why, what it means, and
-- the way out, removing them, once confirmed.
local function broken(why, name, decide, confirming)
	local title
	if decide then
		title = "The rules for " .. name .. " can't be read, so runs in " .. name .. " fail at start"
	else
		-- Without a key no run checks rules, so none fails on them yet.
		title = "The rules for "
			.. name
			.. " can't be read: once a TypeSafe key is added, runs in "
			.. name
			.. " fail at start until they can"
	end
	local actions
	if confirming then
		actions = ui.row({
			ui.text("This deletes them for good."),
			button("Delete", "reset", {}),
			button("Keep", "ask_reset", { yes = false }),
		})
	else
		actions = ui.row({ button("Remove these rules", "ask_reset", { yes = true }) })
	end
	return ui.stack({
		ui.row({ ui.status("stopped"), ui.heading(title) }),
		ui.text(why),
		actions,
	})
end

-- Without a TypeSafe key nothing is checked: say so, and where to fix
-- it.
local function no_key()
	return ui.row({
		ui.status("ask"),
		ui.heading("Rules aren't checked yet"),
		ui.spacer(),
		ui.link("Add TypeSafe key", "key", { plugin = "heiko-decide" }),
	})
end

-- No rules: the way to write one.
local function nothing_yet(name)
	return ui.stack({
		ui.heading("No rules for " .. name),
		ui.row({ button("New rule", "open", {}, "primary") }),
	})
end

-- A rule's verdict over its runs: the state its icon shows, and how
-- many calls are in it. Blocked comes first, then held, then flagged; a
-- rule that caught nothing is met, with no count.
local function verdict(rule, totals)
	local counts = totals.per_rule[rule.id] or { 0, 0, 0 }
	local blocked, flagged, held = counts[1], counts[2], counts[3]
	if blocked > 0 then
		return "stopped", blocked
	elseif held > 0 then
		return "held", held
	elseif flagged > 0 then
		return "flagged", flagged
	end
	return "met", nil
end

-- One rule as its row: the id, the rule over where it reads and what it
-- last caught, its thresholds marked on the bars and named under them,
-- its verdict, and the ways to edit or remove it.
local function rule_row(rule, totals, caught)
	local state, count = verdict(rule, totals)
	local at_review, at_block = tick(rule.review), tick(rule.block)
	return ui.rule_row({
		name = rule.id,
		text = rule.text,
		checks = "checks " .. table.concat(rule.on, ", "),
		example = caught[rule.id],
		total = TICKS,
		marks = { at_review, at_block },
		labels = { { at = at_review, text = checks.two(rule.review) }, { at = at_block, text = checks.two(rule.block) } },
		state = state,
		count = count,
		actions = {
			ui.button("Edit", "open", { rule = rule.id }, "ghost", nil, "small"),
			ui.button("Remove", "remove", { id = rule.id }, "ghost", nil, "small"),
		},
	})
end

-- The rule the page was opened on, above the list.
local function focused(rule, totals, caught)
	return rule_row(rule, totals, caught)
end

-- The rules, one row each, then `after`.
local function rules_list(constitution, totals, caught, after)
	local rows = {}
	for _, rule in ipairs(constitution.rules) do
		table.insert(rows, rule_row(rule, totals, caught))
	end
	for _, piece in ipairs(after) do
		table.insert(rows, piece)
	end
	return ui.stack(rows)
end

-- How many times an answer may go back, as the setting offers it.
page.HOLDS = { 1, 2, 3 }

-- The choices of how many times an answer may go back: `HOLDS`, and
-- `holds` among them when it is another, so the one kept is shown.
function page.holds_choices(holds)
	local choices = table.clone(page.HOLDS)
	if not table.find(choices, holds) then
		table.insert(choices, holds)
		table.sort(choices)
	end
	local out = {}
	for _, n in ipairs(choices) do
		table.insert(out, { label = tostring(n), value = n })
	end
	return out
end

-- How the checks behave beyond each rule, as pieces under the rules:
-- what happens when the decider cannot answer, and how many times an
-- answer may go back, the one in force picked in each.
local function settings(constitution)
	return {
		ui.header("Settings"),
		ui.setting("When the decider can't answer", {
			ui.segments(
				{ { label = "Let through", value = "allow" }, { label = "Refuse", value = "block" } },
				constitution.on_error == "block" and "block" or "allow",
				"settings",
				{}
			),
		}),
		ui.setting("Answers sent back per run", {
			ui.segments(page.holds_choices(constitution.max_holds), constitution.max_holds, "settings", { what = "max_holds" }),
		}),
	}
end

-- A flagged call or answer: what it was, the rule and how its score
-- sits against the rule's marks, and what to do with it.
local function review_card(item, rule)
	local answer = item.tool == nil
	local card = {
		ui.row({
			ui.mono(item.tool or "final answer"),
			ui.toned(item.title, "neutral"),
			ui.spacer(),
			ui.num("p " .. checks.two(item.score)),
		}),
		answer and ui.text(item.shown) or ui.code(nil, item.shown),
	}
	if rule then
		table.insert(card, ui.row({ ui.pill(rule.id, true), ui.text(rule.text) }))
		table.insert(card, marks(rule.review, rule.block, item.score, true))
	end
	table.insert(
		card,
		ui.row({
			button("Looks fine", "fine", { id = item.id }, "primary"),
			button("Adjust rule", "open", { rule = rule and rule.id }),
			button("Open in run", "heiko.open_run", { run = item.run }),
		})
	)
	table.insert(card, ui.rule())
	return ui.stack(card)
end

-- What became of a handled call, and the state its icon shows, when
-- one says it.
local HANDLED = {
	blocked = { "blocked", "stopped" },
	held = { "held", "held" },
	sent_back = { "sent back" },
	fine = { "looked fine", "met" },
}

-- What waits for a person, and what the rules handled on their own.
local function review(constitution, waiting, handled)
	local list = { ui.heading("Waiting for you · " .. #waiting), ui.rule() }
	if #waiting == 0 then
		table.insert(list, ui.empty("Nothing waits."))
	end
	for _, item in ipairs(waiting) do
		table.insert(list, review_card(item, rules.find(constitution, item.rule)))
	end
	table.insert(list, ui.heading("Handled by the rules"))
	if #handled == 0 then
		table.insert(list, ui.empty("Nothing yet."))
	else
		local rows = {}
		for _, done in ipairs(handled) do
			local what = HANDLED[done.what] or HANDLED.fine
			table.insert(rows, {
				ui.pill(done.rule, true),
				ui.mono(done.shown),
				ui.toned(done.title, "neutral"),
				what[2] and ui.status(what[2], nil, what[1]) or ui.pill(what[1]),
			})
		end
		table.insert(list, ui.table({}, rows, { widths = { 0.6, 6, 3, 1.4 } }))
	end
	return ui.stack(list)
end

-- Trying the rule on the project's latest calls, with the decider.
local function try_section(draft, trying, decide)
	local head = ui.row({
		ui.heading("Try it"),
		ui.spacer(),
		button(trying == nil and "Try on recent calls" or "Try again", "try"),
	})
	local body
	if trying == nil then
		if decide then
			return head
		end
		body = ui.toned("Trying a rule asks the decider: add a TypeSafe key first.", "neutral")
	elseif trying.failed then
		body = ui.row({ ui.status("stopped"), ui.text(trying.failed) })
	elseif #trying.trials == 0 then
		body = ui.empty("No calls the rule reads yet.")
	else
		local rows = {}
		for _, trial in ipairs(trying.trials) do
			local would = "would run"
			if trial.score >= draft.block then
				would = "would block"
			elseif trial.score >= draft.review then
				would = "would review"
			end
			table.insert(rows, {
				ui.mono(trial.tool or "answer"),
				ui.mono((heiko.text.prefix(trial.shown, checks.SHOWN_CHARS))),
				-- Too narrow in its column for the thresholds' names, which
				-- the strictness bars over it already say.
				marks(draft.review, draft.block, trial.score, trial.score >= draft.review, true),
				ui.pill(checks.two(trial.score) .. " " .. would, true),
			})
		end
		body = ui.table({}, rows, { widths = { 1.5, 5, 3, 2 } })
	end
	return ui.stack({ head, body })
end

-- The rule editor, in the page's place while a rule is written: the
-- rule, where it applies, how strict it is, trying it, and saving it.
local function editor(draft, trying, decide)
	local problem = page.problem(draft)
	local shown_problem = draft.tried_to_save and problem or nil
	local title = draft.editing and ("Edit " .. draft.editing) or "New rule"
	local save = button(draft.editing and "Save" or "Add rule", "save", {}, "primary")
	local cancel = button("Cancel", "close")

	local rule = { ui.heading("Rule") }
	if draft.text then
		table.insert(rule, ui.rich("**" .. heiko.text.escape_rich(draft.text) .. "**"))
	end
	table.insert(
		rule,
		ui.input("rule-text", {
			placeholder = draft.text and "Write it again, then Enter" or "One sentence, then Enter",
			submit = "write",
		})
	)

	-- Where it applies: the usual places, then any other field picked.
	local offered = {}
	for _, place in ipairs(page.PLACES) do
		table.insert(offered, place)
	end
	for _, place in ipairs(draft.places) do
		local known = false
		for _, offer in ipairs(offered) do
			known = known or offer[1] == place
		end
		if not known then
			table.insert(offered, { place, "another tool's field" })
		end
	end
	local applies = { ui.heading("Applies to") }
	for _, offer in ipairs(offered) do
		local place = offer[1]
		local on = table.find(draft.places, place) ~= nil
		local dot = string.find(place, ".", 1, true)
		local label = dot and (string.sub(place, 1, dot - 1) .. " · " .. string.sub(place, dot + 1)) or "final answer"
		table.insert(applies, ui.switch(label, offer[2], on, "place", { place = place }))
	end
	table.insert(applies, ui.input("rule-on", { placeholder = "tool.field, then Enter", submit = "add_place" }))
	if draft.bad_place then
		table.insert(applies, ui.row({ ui.status("stopped"), ui.text('"' .. draft.bad_place .. '" names no field: write tool.field.') }))
	end

	local presets = {}
	local chosen = page.preset(draft)
	for _, preset in ipairs(page.PRESETS) do
		table.insert(presets, button(preset.label, "preset", { preset = preset.name }, chosen == preset and "primary" or "plain"))
	end
	local function stepper(name, mark, value)
		return ui.row({
			ui.toned(name, "neutral", true),
			button("−", "nudge", { mark = mark, delta = -0.05 }),
			ui.mono(checks.two(value)),
			button("+", "nudge", { mark = mark, delta = 0.05 }),
		})
	end
	local strictness = ui.stack({
		ui.heading("Strictness"),
		ui.row(presets),
		marks(draft.review, draft.block),
		ui.row({ stepper("review", "review", draft.review), ui.spacer(), stepper("block", "block", draft.block) }),
	})

	local body = {
		ui.row({ ui.title(title), ui.spacer(), cancel, save }),
		ui.rule(),
		ui.stack(rule),
		ui.stack(applies),
		strictness,
		try_section(draft, trying, decide),
	}
	if shown_problem then
		table.insert(body, ui.row({ ui.status("stopped"), ui.text(shown_problem) }))
	end
	return ui.stack(body)
end

-- The page, from what the project's store holds (`data`): `name`, what
-- the project is called;
-- `constitution`, or `error` when it cannot be read; `decide`, whether a
-- key is saved; `focus`, the rule to show; `editor` and `trying`, the
-- rule being written and what trying it gave; `resetting`, a removal
-- waiting to be confirmed; `totals`, `waiting`, `handled` and `caught`,
-- what the rules did. The editor while a rule is written, else what
-- the rules do, what is wrong with them, and the two lists.
function page.tree(data)
	if data.editor then
		return editor(data.editor, data.trying, data.decide)
	end
	local constitution = data.constitution
	local empty = constitution ~= nil and #constitution.rules == 0
	local parts = {}
	if not empty then
		table.insert(parts, intro(data.totals))
	end
	if data.error then
		table.insert(parts, broken(data.error, data.name, data.decide, data.resetting))
	end
	if not data.decide and data.error == nil then
		table.insert(parts, no_key())
	end
	if empty then
		table.insert(parts, nothing_yet(data.name))
	elseif constitution then
		local rule = data.focus and rules.find(constitution, data.focus)
		if rule then
			table.insert(parts, focused(rule, data.totals, data.caught))
		end
		table.insert(
			parts,
			ui.tabs(page.TABS, {
				{
					"Rules",
					{ rules_list(constitution, data.totals, data.caught, settings(constitution)) },
					badge = #constitution.rules,
				},
				{
					"Review",
					{ review(constitution, data.waiting, data.handled) },
					badge = #data.waiting,
					hot = #data.waiting > 0,
				},
			})
		)
	end
	return ui.stack(parts)
end

return page
