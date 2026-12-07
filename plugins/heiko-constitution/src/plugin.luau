-- Checks a run's tool calls and final answer against the project's
-- rules, asking the decider how likely each rule is broken (ADR 0050;
-- docs/reference/constitution.md). Before a call, the rules that name
-- one of its arguments are asked about in one request: the decider sees only
-- those fields, as the model wrote them. At or past a rule's block mark
-- the call is refused with the rule, between review and block it runs,
-- flagged for a person. Before the run stops, the rules on the final
-- answer are checked the same way, and a broken one sends the answer
-- back, up to `max_holds` times. When the decider cannot answer, `on_error`
-- decides. The rules, the review queue and what the checks did live in
-- the project's store; the page edits them, and an edit applies from
-- the next tool call.
local heiko = require("heiko")
local ui = heiko.ui
local rules = require("rules")
local checks = require("checks")
local page = require("page")
local inbox = require("inbox")

local store = heiko.store

-- How many past calls, and answers, the store keeps for Try it.
local SAMPLE_CALLS = 24
local SAMPLE_ANSWERS = 3

-- A call's arguments past this, as JSON, are not kept for Try it.
local SAMPLE_BYTES = 64 * 1024

-- How many of what the rules handled the page lists.
local HANDLED = 30

-- How many run summaries the store keeps so it stays bounded.
local MAX_RUNS = 200

-- How long a run's title, its first message's first line, may be.
local TITLE_CHARS = 60

-- The project's constitution, checked; none stored is no rules.
-- Else nil and why.
local function constitution_of()
	return rules.from_stored(store.get("constitution"))
end

-- `constitution` as the store keeps it.
local function stored(constitution)
	return { on_error = constitution.on_error, max_holds = constitution.max_holds, rules = constitution.rules }
end

-- Puts `entry` first in `list`, unless it is there already, keeping at
-- most `most`.
local function newest(list, entry, most)
	local key = json.encode(entry)
	local kept = array({ entry })
	for _, known in ipairs(list or {}) do
		if #kept < most and json.encode(known) ~= key then
			table.insert(kept, known)
		end
	end
	return kept
end

-- Keeps a call for Try it, when a rule, or a place the editor offers,
-- reads its tool.
local function sample_call(constitution, call)
	local tools = constitution and rules.tools(constitution) or {}
	for _, place in ipairs(page.PLACES) do
		local target = rules.target(place[1])
		if not target.final then
			tools[target.tool] = true
		end
	end
	if not tools[call.name] or #json.encode(call.args) > SAMPLE_BYTES then
		return
	end
	store.transact(function(tx)
		local samples = heiko.values.copy(tx.get("samples") or {})
		samples.calls = newest(samples.calls, { tool = call.name, args = call.args }, SAMPLE_CALLS)
		tx.put("samples", samples)
	end)
end

local function sample_answer(answer)
	if answer == "" then
		return
	end
	store.transact(function(tx)
		local samples = heiko.values.copy(tx.get("samples") or {})
		samples.answers = newest(samples.answers, answer, SAMPLE_ANSWERS)
		tx.put("samples", samples)
	end)
end

-- Something the rules handled, for the page's list.
local function handled(entry)
	store.transact(function(tx)
		local list = heiko.values.copy_list(tx.get("handled") or {})
		table.insert(list, entry)
		while #list > HANDLED do
			table.remove(list, 1)
		end
		tx.put("handled", list)
	end)
end

-- A flagged call or answer, for a person to look at.
local function waiting(item)
	local id = store.transact(function(tx)
		local seq = (tx.get("seq") or 0) + 1
		local next_id = string.format("review/%09d", seq)
		local copy = heiko.values.copy(item)
		copy.id = next_id
		tx.put("seq", seq)
		tx.put(next_id, copy)
		return next_id
	end)
	item.id = id
end

-- What rule `rule` last caught, for its caption.
local function caught(rule, shown)
	local snippet = heiko.text.prefix(heiko.text.first_line(shown), TITLE_CHARS)
	store.transact(function(tx)
		local last = heiko.values.copy(tx.get("caught") or {})
		last[rule] = snippet
		tx.put("caught", last)
	end)
end

-- Prunes the oldest `run/*` entries beyond `MAX_RUNS` so the store stays bounded.
local function prune_runs(keep_key)
	local entries = store.list("run/")
	if #entries <= MAX_RUNS then
		return
	end
	table.sort(entries, function(a, b)
		local ta = type(a.value) == "table" and tonumber(a.value.updated_at) or 0
		local tb = type(b.value) == "table" and tonumber(b.value.updated_at) or 0
		if ta ~= tb then
			return ta < tb
		end
		return a.key < b.key
	end)
	local excess = #entries - MAX_RUNS
	local dropped = 0
	for _, entry in ipairs(entries) do
		if dropped >= excess then
			break
		end
		if entry.key ~= keep_key then
			store.delete(entry.key)
			dropped += 1
		end
	end
end

-- Folds a check's `records` into the run's state and keeps what the
-- project's page shows of them: the run's counts, what waits for a
-- person, and what the rules handled. `call` is the call checked (nil
-- for the final answer), `shown` what its rules read, and `answer` the
-- final answer. The run's state is folded first, in one step; the store's
-- reads after it may wait, and its last write reads the state again.
local function apply(model, env, records, call, shown, answer)
	local state = checks.state(model)
	for _, record in ipairs(records) do
		checks.fold(state, record, answer, shown)
	end
	local title = state.title or env.run.id
	if call ~= nil then
		local verdict = (state.calls[call.id] or {}).verdict
		if verdict and verdict.kind == "blocked" then
			handled({ what = "blocked", shown = call.name .. " " .. shown, rule = verdict.rule, title = title })
		elseif verdict then
			waiting({
				run = env.run.id,
				tool = call.name,
				shown = shown,
				rule = verdict.rule,
				score = verdict.score,
				title = title,
			})
		end
		if verdict then
			caught(verdict.rule, shown)
		end
	end
	for _, record in ipairs(records) do
		if record.kind == "held" then
			handled({ what = "held", shown = "final answer", rule = record.rule, title = title })
			caught(record.rule, title)
		elseif record.kind == "flagged" and record.call_id == nil then
			waiting({
				run = env.run.id,
				shown = heiko.text.prefix(answer or "", checks.SHOWN_CHARS),
				rule = record.rule,
				score = record.score,
				title = title,
			})
		end
	end
	-- The state as it is now, after the store's reads.
	state = checks.state(model)
	local run_key = "run/" .. env.run.id
	store.put(run_key, { title = state.title or env.run.id, stats = state.stats, updated_at = heiko.now(env) })
	prune_runs(run_key)
	store.bump()
end

-- The fields every rule about a call reads, as one text.
local function shown_of(about)
	local fields, names = {}, {}
	for _, found in ipairs(about) do
		for _, name in ipairs(found.names) do
			if fields[name] == nil then
				table.insert(names, name)
			end
			fields[name] = found.fields[name]
		end
	end
	return (heiko.text.prefix(checks.shown(fields, names), checks.SHOWN_CHARS))
end

-- One of its notes, as a line of words (ADR 0073): a check the decider
-- could not answer, or an answer held or flagged under a rule, with how
-- many times it may still go back; the rule's own words open under it.
local function note_tree(note)
	local held = note.held
	if held == nil then
		return { text = note.text .. " · " .. note.detail, tone = "bad" }
	end
	local text = (held.kind == "held" and "Held, sent back" or "Flagged for review") .. " under " .. held.rule
	if held.hold and held.max_holds then
		text ..= " · hold " .. held.hold .. " of " .. held.max_holds
	end
	return { text = text, tone = "warn", body = ui.text(held.rule .. ": " .. held.text) }
end

-- How many ticks a score's strip has.
local TICKS = 20

-- The rule `rule` on the page of the project with the id `project`.
local function rule_link(label, project, rule)
	return ui.link(label, "rules", { params = { project = project, rule = rule } })
end

-- What the checks draw on a call's card: beside its title, the rule
-- that flagged it and its score with a way to review it, or quietly the
-- scores that passed; under a blocked one, a row: the rule, then the decider's
-- score against the rule's marks, which the card puts beside it.
local function call_tree(call, project)
	local verdict = call.verdict
	if verdict and verdict.kind == "flagged" then
		return {
			badge = ui.row({
				ui.mono(verdict.rule .. " " .. checks.two(verdict.score)),
				rule_link("review", project, verdict.rule),
			}),
			mark = "flagged",
		}
	elseif verdict then
		-- The bars' two marks, each named under it.
		local marked, labels = {}, {}
		for _, mark in ipairs({ { "review", verdict.review }, { "block", verdict.block } }) do
			if mark[2] then
				local at = math.clamp(math.floor(mark[2] * TICKS + 0.5), 0, TICKS - 1)
				table.insert(marked, at)
				table.insert(labels, { at = at, text = mark[1] })
			end
		end
		local rule = { rule_link("Rule " .. verdict.rule, project, verdict.rule) }
		if verdict.text then
			table.insert(rule, ui.text(verdict.text))
		end
		local score = {
			ui.row({ ui.toned("p(violation)", "neutral"), ui.spacer(), ui.toned(checks.two(verdict.score), "bad", true) }),
			ui.bars(math.floor(verdict.score * TICKS + 0.5), { total = TICKS, look = "hot", marks = marked, labels = labels }),
		}
		return {
			body = ui.row({ ui.stack(rule), ui.stack(score) }),
			mark = "blocked",
			reason = verdict.reason,
		}
	end
	if #call.scores == 0 then
		return nil
	end
	local scores = {}
	for _, score in ipairs(call.scores) do
		table.insert(scores, score.rule .. " " .. checks.two(score.score))
	end
	return { badge = ui.mono(table.concat(scores, " · ")) }
end

-- The inspector's section: what the checks did, and a flagged call to
-- review once the run is done; nothing before anything is checked.
local function inspector(state)
	local stats = state.stats
	if checks.is_empty(stats) then
		return nil
	end
	local function with_rules(list)
		if #list == 0 then
			return "0"
		end
		return #list .. " (" .. table.concat(list, ", ") .. ")"
	end
	local held = with_rules(stats.held)
	if stats.max_holds and #stats.held > 0 then
		held = #stats.held .. " of " .. stats.max_holds .. " (" .. table.concat(stats.held, ", ") .. ")"
	end
	local section = {
		ui.heading("Constitution checks"),
		ui.rows({
			{ "calls checked", stats.calls },
			{ "answers checked", stats.answers },
			{ "questions asked", stats.questions },
			{ "blocked", with_rules(stats.blocked) },
			{ "flagged", with_rules(stats.flagged) },
			{ "held", held },
		}),
	}
	if #stats.flagged > 0 and not state.live then
		table.insert(section, rule_link("review the flagged call", state.project, stats.flagged[1]))
	end
	return ui.stack(section)
end

-- The project's page: its rules, the editor, and what waits for
-- review, from its store.
local function rules_page(params, _, env)
	local data = {
		name = env.project.name,
		decide = env.run.decide == true,
		focus = params.rule,
		editor = store.get("editor"),
		trying = store.get("trying"),
		resetting = store.get("resetting") == true,
		handled = store.get("handled") or {},
		caught = store.get("caught") or {},
		waiting = {},
	}
	local constitution, why = constitution_of()
	if constitution then
		data.constitution = constitution
	else
		data.error = rules.errors.invalid(env.project.name, why)
	end
	local runs = {}
	for _, entry in ipairs(store.list("run/")) do
		table.insert(runs, entry.value.stats)
	end
	data.totals = checks.totals(runs)
	for _, entry in ipairs(store.list("review/")) do
		table.insert(data.waiting, entry.value)
	end
	return page.tree(data)
end

-- Changes the project's constitution with `edit`, which checks what
-- it changes, and saves it; `failed` says what could not be done.
local function edit(env, failed, change, after)
	local err = store.transact(function(tx)
		local constitution, why = rules.from_stored(tx.get("constitution"))
		if constitution == nil then
			return failed .. ": " .. rules.errors.invalid(env.project.name, why)
		end
		local ok, refused = change(constitution)
		if ok == nil then
			return failed .. ": " .. refused
		end
		tx.put("constitution", stored(constitution))
		if after then
			after(tx)
		end
		tx.bump()
		return nil
	end)
	if err ~= nil then
		error(err, 0)
	end
end

-- Changes the rule being written with `change`; `fresh` drops what
-- trying it gave.
local function drafting(fresh, change)
	store.transact(function(tx)
		local draft = tx.get("editor")
		if draft == nil then
			return
		end
		change(draft)
		tx.put("editor", draft)
		if fresh then
			tx.delete("trying")
		end
		tx.bump()
	end)
end

-- The review queue's keys `args` names: `id`, and each of `ids`.
local function queued(args)
	local ids = {}
	table.insert(ids, heiko.values.opt(args.id))
	local many = heiko.values.opt(args.ids)
	for _, id in ipairs(type(many) == "table" and many or {}) do
		table.insert(ids, id)
	end
	-- Only the queue's own: any other key is not an answer's to settle.
	local queue = {}
	for _, id in ipairs(ids) do
		if type(id) == "string" and string.sub(id, 1, #"review/") == "review/" then
			table.insert(queue, id)
		end
	end
	return queue
end

-- Takes each of `ids` that still waits off the review queue, for good,
-- and lists it as handled, `what` saying how; whether any did.
local function settle(ids, what)
	return store.transact(function(tx)
		local list = heiko.values.copy_list(tx.get("handled") or {})
		local changed = false
		for _, id in ipairs(ids) do
			local item = tx.get(id)
			if item ~= nil then
				tx.delete(id)
				local shown = item.tool and (item.tool .. " " .. item.shown) or ("final answer: " .. item.shown)
				table.insert(list, { what = what, shown = shown, rule = item.rule, title = item.title })
				changed = true
			end
		end
		while #list > HANDLED do
			table.remove(list, 1)
		end
		if changed then
			tx.put("handled", list)
			tx.bump()
		end
		return changed
	end)
end

local actions = {
	-- Opens the editor on a new rule, or on `rule`.
	open = function(args, _, env)
		local constitution = constitution_of()
		local rule = constitution and args.rule and rules.find(constitution, args.rule)
		store.transact(function(tx)
			tx.put("editor", page.draft(rule))
			tx.delete("trying")
			tx.bump()
		end)
	end,
	close = function(_, _, env)
		store.transact(function(tx)
			tx.delete("editor")
			tx.delete("trying")
			tx.bump()
		end)
	end,
	-- Enter in the rule's field: what it said is the rule.
	write = function(args, _, env)
		drafting(false, function(draft)
			if heiko.text.trim(args.text or "") ~= "" then
				draft.text = args.text
			end
		end)
	end,
	place = function(args, _, env)
		drafting(true, function(draft)
			page.toggle_place(draft, args.place)
		end)
	end,
	-- Enter in the field's field: the field it names.
	add_place = function(args, _, env)
		drafting(true, function(draft)
			page.add_place(draft, args.text or "")
		end)
	end,
	preset = function(args, _, env)
		drafting(false, function(draft)
			local preset = page.preset_named(args.preset)
			if preset then
				draft.review, draft.block = preset.review, preset.block
			end
		end)
	end,
	nudge = function(args, _, env)
		drafting(false, function(draft)
			page.nudge(draft, args.mark, args.delta)
		end)
	end,
	-- Adds or saves the rule; with something missing, the editor says
	-- what.
	save = function(_, _, env)
		local draft = store.get("editor")
		if draft == nil then
			return
		end
		if page.problem(draft) then
			store.transact(function(tx)
				local current = tx.get("editor")
				if current == nil then
					return
				end
				current.tried_to_save = true
				tx.put("editor", current)
				tx.bump()
			end)
			return
		end
		local text = heiko.text.trim(draft.text)
		local function clear_editor(tx)
			tx.delete("editor")
			tx.delete("trying")
		end
		if draft.editing then
			edit(env, "Could not save the rule", function(constitution)
				return rules.replace(constitution, draft.editing, text, draft.places, draft.review, draft.block)
			end, clear_editor)
		else
			edit(env, "Could not add the rule", function(constitution)
				return rules.add(constitution, text, draft.places, draft.review, draft.block)
			end, clear_editor)
		end
	end,
	-- Tries the rule being written on the latest calls and answers it
	-- reads, with the decider.
	try = function(_, _, env)
		local draft = store.get("editor")
		if draft == nil then
			return
		end
		if page.problem(draft) then
			store.transact(function(tx)
				local current = tx.get("editor")
				if current == nil then
					return
				end
				current.tried_to_save = true
				tx.put("editor", current)
				tx.bump()
			end)
			return
		end
		if not env.run.decide then
			store.transact(function(tx)
				tx.put("trying", { failed = "Trying a rule asks the decider: add a TypeSafe key on the Models screen." })
				tx.bump()
			end)
		else
			local calls, answers = page.trial_samples(draft, store.get("samples") or {})
			local trials, cost = page.try(draft, calls, answers)
			-- The rule as it is now: changed or closed while the decider answered,
			-- what it gave is not this rule's.
			store.transact(function(tx)
				if not heiko.values.same(tx.get("editor"), draft) then
					return
				end
				if trials == nil then
					tx.put("trying", { failed = cost })
				else
					tx.put("trying", { trials = trials, cost = cost })
				end
				tx.bump()
			end)
		end
	end,
	remove = function(args, _, env)
		edit(env, "Could not remove the rule", function(constitution)
			rules.remove(constitution, args.id)
			return true
		end)
	end,
	-- What happens to what the decider cannot answer (`value`, as the segments
	-- send it: block or allow), or how many times an answer may go back
	-- (`max_holds`, or `value` with `what = "max_holds"`).
	settings = function(args, _, env)
		edit(env, "Could not save the constitution", function(constitution)
			local max_holds = args.max_holds
			if args.what == "max_holds" then
				max_holds = args.value
			elseif args.value ~= nil then
				constitution.on_error = args.value == "block" and "block" or "allow"
			end
			if max_holds ~= nil then
				local n = tonumber(max_holds)
				if n ~= nil and n == n and math.abs(n) ~= math.huge then
					constitution.max_holds = math.clamp(math.floor(n), 0, page.MAX_HOLDS)
				end
			end
			return true
		end)
	end,
	-- Asks to remove rules that cannot be read, to be confirmed, or
	-- takes the question back.
	ask_reset = function(args, _, env)
		store.transact(function(tx)
			if args.yes then
				tx.put("resetting", true)
			else
				tx.delete("resetting")
			end
			tx.bump()
		end)
	end,
	-- Removes them, as confirmed: no rules, to start again.
	reset = function(_, _, env)
		store.transact(function(tx)
			tx.put("constitution", stored(rules.default()))
			tx.delete("resetting")
			tx.bump()
		end)
	end,
	-- A flagged call or answer looked fine: off the queue, for good.
	-- `id` is one of the queue's, or `ids` several: a held answer the
	-- person lets through from the inbox.
	fine = function(args)
		settle(queued(args), "fine")
	end,
	-- The person sends a held final answer back from the inbox: its run
	-- is told each rule it breaks, and answers again. `ids` are the
	-- queue's, all of one run. A run that takes no message keeps the
	-- answer waiting, and says why.
	send_back = function(args)
		local run, reasons, told = nil, {}, {}
		local constitution = constitution_of()
		local ids = {}
		for _, id in ipairs(queued(args)) do
			local item = store.get(id)
			if item ~= nil and item.tool == nil and (run == nil or item.run == run) then
				run = item.run
				table.insert(ids, id)
				if not told[item.rule] then
					told[item.rule] = true
					local rule = constitution and rules.find(constitution, item.rule)
					table.insert(reasons, inbox.reason(item.rule, rule and rule.text))
				end
			end
		end
		if run == nil then
			return
		end
		local ok, why = heiko.try(heiko.cmd.chats.steer({ run = run, text = table.concat(reasons, "\n") }))
		if not ok then
			error("Could not send the answer back: " .. tostring(why), 0)
		end
		settle(ids, "sent_back")
	end,
}

return heiko.plugin({
	-- It steers a chat only as the person sends a held answer back.
	uses = { decide = true, store = true, chats = true },
	-- The page lets an answer go back up to ten times.
	continues = page.MAX_HOLDS,

	-- As a message comes in: what the checks say before anything is
	-- checked. Rules that cannot be read fail the run, once there is a
	-- key to check them with: they are never skipped.
	start = function(plan, model, env)
		local state = checks.state(model)
		state.holds = 0
		state.live = true
		state.project = env.run.project
		if state.title == nil then
			local raw_input = heiko.values.opt(plan.input)
			state.title = heiko.text.prefix(heiko.text.first_line(type(raw_input) == "string" and raw_input or ""), TITLE_CHARS)
		end
		if not env.run.decide then
			state.starting = checks.starting(false)
			return nil
		end
		local constitution, why = constitution_of()
		state = checks.state(model)
		if constitution == nil then
			state.starting = checks.starting(true, nil)
			return heiko.fail(rules.errors.invalid(env.project.name, why))
		end
		state.starting = checks.starting(true, #constitution.rules)
		return nil
	end,

	-- Before a call: the rules that read one of its fields, all in one
	-- request.
	before_tool = function(call, model, env)
		local constitution = constitution_of()
		sample_call(constitution, call)
		if not env.run.decide or constitution == nil then
			return nil
		end
		local about = rules.for_call(constitution, call.name, call.args)
		if #about == 0 then
			return nil
		end
		local shown = shown_of(about)
		local scores, cost = heiko.decide.scores(checks.call_request(call.name, about), checks.question_ids(#about))
		local records, reason
		if scores == nil then
			local record
			record, reason = checks.call_failed(call, cost, constitution.on_error)
			records = { record }
		else
			records, reason = checks.of_call(call, about, scores, cost)
		end
		apply(model, env, records, call, shown, nil)
		if reason then
			return heiko.block(reason)
		end
		return nil
	end,

	-- Before the run stops: the rules on the final answer.
	before_stop = function(stop, model, env)
		local constitution = constitution_of()
		local raw_text = heiko.values.opt(stop.text)
		local answer = type(raw_text) == "string" and raw_text or ""
		sample_answer(answer)
		if not env.run.decide or constitution == nil then
			return nil
		end
		local found = rules.for_final_answer(constitution)
		if #found == 0 then
			return nil
		end
		local scores, cost = heiko.decide.scores(checks.answer_request(answer, found), checks.question_ids(#found))
		-- The holds as they are now, after the decider answered.
		local holds = model.holds or 0
		local records, message
		if scores == nil then
			local record
			record, message = checks.answer_failed(cost, constitution.on_error, holds, constitution.max_holds)
			records = { record }
		else
			records, message = checks.of_answer(found, scores, cost, holds, constitution.max_holds)
		end
		-- The hold is counted before the store's reads in `apply`, so
		-- nothing comes between reading the holds and counting this one.
		local state = checks.state(model)
		if message ~= nil then
			state.holds = holds + 1
		end
		apply(model, env, records, nil, nil, answer)
		if message == nil then
			return nil
		end
		state = checks.state(model)
		-- Its note says it: the message draws as nothing.
		state.said[message] = true
		return heiko.continue(message)
	end,

	run_end = function(_, model)
		model.live = nil
	end,

	-- Of a frozen copy: what `checks.state` would fill in is read as
	-- empty, not written.
	view = function(state)
		local notes = {}
		for key, entry in pairs(state.notes or {}) do
			notes[key] = note_tree(entry)
		end
		local calls = {}
		for id, call in pairs(state.calls or {}) do
			calls[id] = call_tree(call, state.project)
		end
		local messages = {}
		for text in pairs(state.said or {}) do
			messages[text] = ui.stack({})
		end
		local shown = { stats = state.stats or checks.stats(), starting = state.starting, live = state.live, project = state.project }
		local status = checks.status(shown)
		return {
			notes = notes,
			calls = calls,
			messages = messages,
			status = status and ui.status_line(status),
			inspector = inspector(shown),
		}
	end,

	actions = actions,
	pages = { rules = rules_page },
	project_nav = { label = "Constitution", page = "rules", icon = "blocked" },
	-- What it keeps of the project: how many rules, how much waits for
	-- review on its page, and its items in the inbox, a final answer a
	-- rule holds each. Its row in the sidebar carries no count and no
	-- mark: what needs the person is in the inbox (ADR 0075).
	project_data = function()
		local constitution = constitution_of()
		local waiting = {}
		for _, entry in ipairs(store.list("review/")) do
			table.insert(waiting, entry.value)
		end
		return {
			rev = store.get("rev") or 0,
			rules = constitution and #constitution.rules or 0,
			waiting = #waiting,
			inbox = inbox.items(waiting, constitution),
		}
	end,
})
