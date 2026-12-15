-- heiko-schedule: a chat wakes itself later (ADR 0039).
--
-- A chat's `schedule` tool leaves it a note for a time to come; when that
-- time comes, the chat takes a turn of heiko's on the note. Once only:
-- repeating is for agents (ADR 0037), whose own `schedule` takes this
-- one's place in their runs. Waking is at least once: a wake-up leaves
-- the store only once its turn started, so heiko closing before then wakes
-- the chat when it starts again, and closing as the turn starts may wake
-- it once more on the same note.
--
-- What a chat has waiting is in the project's store, which the job
-- that wakes chats reads each second, and in the chat's state, which its
-- inspector draws: each turn's `start` reads the store again.
local heiko = require("heiko")
local ui = heiko.ui
local wake = require("wake")
local cmd = heiko.cmd

-- The host's local time of `at`.
local local_time = heiko.time.format

-- What the chat `run` has waiting, soonest first, from `store`.
local function waiting(store, run)
	local list = {}
	for _, item in ipairs(store.list(wake.prefix(run))) do
		table.insert(list, item.value)
	end
	return wake.sort(list)
end

-- The chat's state again from what the store holds of it. A turn woken
-- on `woken` leaves out what woke it, though due: the job that woke it
-- lets go of those once the turn started, after this.
local function refresh(model, env, woken)
	local gone = {}
	for _, one in ipairs(woken or {}) do
		gone[one.name] = true
	end
	local list = array({})
	for _, one in ipairs(waiting(heiko.store, env.run.id)) do
		if not (gone[one.name] and one.at <= heiko.now(env)) then
			local item = table.clone(one)
			item.due = local_time(one.at)
			table.insert(list, item)
		end
	end
	model.waiting = list
end

-- `at` when the model gave `in` or `on`, or why not.
local function when(args, env)
	local now = heiko.now(env)
	local after = heiko.values.opt(args["in"])
	local on = heiko.values.opt(args.on)
	if after ~= nil and on == nil then
		local seconds = heiko.time.duration(after)
		if seconds == nil then
			error("`" .. tostring(after) .. '` is not a duration, like "2h"', 0)
		end
		return now + seconds
	elseif on ~= nil and after == nil then
		local at = heiko.time.parse(on)
		if at == nil then
			error(
				"`"
					.. tostring(on)
					.. '` is not a local date and time, like "'
					.. local_time(now + 86400)
					.. '"',
				0
			)
		end
		return at
	end
	error('Say when with one of `in` ("2h") or `on` (a local date and time)', 0)
end

-- The fields `schedule` takes; `every`, `at` and `days` are read only
-- to say why they are refused.
local FIELDS = { name = true, note = true, ["in"] = true, on = true }

local function schedule(args, model, env)
	if env.run.kind == "sub_agent" then
		error(wake.SUB_AGENTS, 0)
	end
	for field in pairs(args) do
		if not FIELDS[field] and field ~= "every" and field ~= "at" and field ~= "days" then
			error("unknown field `" .. tostring(field) .. "`", 0)
		end
	end
	local name = heiko.text.trim(tostring(heiko.values.opt(args.name) or ""))
	if not wake.valid_name(name) then
		error(
			"`" .. name .. "` cannot name a wake-up: lower-case letters, digits, `-` and `_`, starting with a letter, at most 40",
			0
		)
	end
	local note = heiko.text.trim(tostring(heiko.values.opt(args.note) or ""))
	if note == "" then
		error("Leave yourself a note: what to do then", 0)
	end
	if heiko.values.opt(args.every) ~= nil or heiko.values.opt(args.at) ~= nil or heiko.values.opt(args.days) ~= nil then
		error(wake.NO_REPEATS, 0)
	end
	local now = env.now.unix
	local at = when(args, env)
	local horizon_err = heiko.time.check_horizon(at, now, local_time)
	if horizon_err ~= nil then
		error(horizon_err, 0)
	end
	local run = env.run.id
	local key = wake.key(run, name)
	local replaced = heiko.store.get(key) ~= nil
	if not replaced and #waiting(heiko.store, run) >= wake.MAX_WAITING then
		error("This chat has " .. wake.MAX_WAITING .. " waiting, the most it may: cancel some first", 0)
	end
	heiko.store.put(key, { run = run, name = name, note = note, at = at, made = now, by = "agent" })
	refresh(model, env)
	local due_text = local_time(at)
	return heiko.reply(
		(replaced and "Replaced" or "Scheduled") .. " `" .. name .. "` for " .. due_text .. ". This chat wakes then with your note.",
		{ name = name, note = note, at = due_text, replaced = replaced }
	)
end

local function scheduled(_, _, env)
	local list = waiting(heiko.store, env.run.id)
	local now = local_time(env.now.unix)
	if #list == 0 then
		return heiko.reply("It is " .. now .. ". Nothing is scheduled.", { waiting = array({}) })
	end
	local lines = { "It is " .. now .. ". " .. #list .. " of the " .. wake.MAX_WAITING .. " this chat may have:" }
	local waiting_ = array({})
	for _, one in ipairs(list) do
		local first = heiko.text.first_line(one.note)
		local due_text = local_time(one.at)
		table.insert(lines, "- " .. one.name .. " · " .. due_text .. " · " .. first)
		table.insert(waiting_, { key = one.name, value = due_text .. " · " .. first })
	end
	return heiko.reply(table.concat(lines, "\n"), { waiting = waiting_ })
end

-- Cancels what the chat scheduled as `name`: whether there was one.
local function cancel(name, model, env)
	local key = wake.key(env.run.id, heiko.text.trim(tostring(name)))
	local had = heiko.store.get(key) ~= nil
	heiko.store.delete(key)
	refresh(model, env)
	return had
end

-- When the person's `text` says: a while (`2h`) or a local date and
-- time; or nil and why.
local function when_said(text, env)
	local said = heiko.text.trim(tostring(text or ""))
	if said == "" then
		return nil, "Say when: a while, like 2h, or a local date and time"
	end
	local now = heiko.now(env)
	local seconds = heiko.time.duration(said)
	local at = seconds ~= nil and now + seconds or heiko.time.parse(said)
	if at == nil then
		return nil, "`" .. said .. '` is neither a while, like "2h", nor a local date and time, like "' .. local_time(now + 86400) .. '"'
	end
	local horizon_err = heiko.time.check_horizon(at, env.now.unix, local_time)
	if horizon_err ~= nil then
		return nil, horizon_err
	end
	return at
end

local function alert(title, message)
	heiko.give(heiko.cmd.interface("alert", { title = title, message = message }))
end

local function clear_inputs()
	heiko.give(heiko.cmd.interface("draft", { id = wake.NOTE_INPUT, text = "" }))
	heiko.give(heiko.cmd.interface("draft", { id = wake.WHEN_INPUT, text = "" }))
end

-- When the form's quick choice `seconds`, or else its typed time, says.
local function form_time(args, env)
	local seconds = tonumber(args.seconds)
	if seconds ~= nil then
		return heiko.now(env) + seconds
	end
	local drafts = args.drafts or env.drafts or {}
	return when_said(drafts[wake.WHEN_INPUT], env)
end

-- The person schedules a follow-up of their own on this chat: the form's
-- note, at the form's time.
local function create(args, model, env)
	local drafts = args.drafts or env.drafts or {}
	local note = heiko.text.trim(tostring(drafts[wake.NOTE_INPUT] or ""))
	if note == "" then
		alert("What should the chat do then?", "Write the follow-up's note: what to look at when it wakes.")
		return nil
	end
	local at, why = form_time(args, env)
	if at == nil then
		alert("When?", why)
		return nil
	end
	local run = env.run.id
	local list = waiting(heiko.store, run)
	if #list >= wake.MAX_WAITING then
		alert("Too many follow-ups", "This chat has " .. wake.MAX_WAITING .. " waiting, the most it may: cancel some first.")
		return nil
	end
	local taken = {}
	for _, one in ipairs(list) do
		taken[one.name] = true
	end
	local name = wake.next_name(taken)
	local state = wake.machine:step(wake.machine.initial, {
		event = "schedule",
		run = run,
		name = name,
		note = note,
		at = at,
		made = env.now.unix,
		by = "you",
	})
	local key = wake.key(run, name)
	-- Only if the name is still free: the model may have taken it meanwhile.
	if not heiko.store.commit({ expect = { [key] = json.null }, put = { [key] = wake.record_of(state) } }) then
		alert("Try again", "This chat's follow-ups changed meanwhile.")
		return nil
	end
	model.composing = nil
	clear_inputs()
	refresh(model, env)
	return nil
end

-- The person moves the follow-up `name` to another time: only its time
-- changes, and only while it still waits.
local function reschedule(args, model, env)
	local run = env.run.id
	local name = heiko.text.trim(tostring(args.name or ""))
	local key = wake.key(run, name)
	local stored = heiko.store.get(key)
	if stored == nil then
		model.rescheduling = nil
		refresh(model, env)
		alert("Nothing to move", "`" .. name .. "` already woke the chat, or was cancelled.")
		return nil
	end
	local at, why = form_time(args, env)
	if at == nil then
		alert("When?", why)
		return nil
	end
	local state = wake.machine:step(wake.state_of(stored), { event = "reschedule", at = at })
	-- Against what was read: the job may wake it, or the model replace
	-- it, between the read and this write.
	if not heiko.store.commit({ expect = { [key] = stored }, put = { [key] = wake.record_of(state) } }) then
		model.rescheduling = nil
		refresh(model, env)
		alert("It changed meanwhile", "`" .. name .. "` woke the chat or was replaced as you moved it.")
		return nil
	end
	model.rescheduling = nil
	clear_inputs()
	refresh(model, env)
	return nil
end

local function unschedule(args, model, env)
	local name = tostring(args.name)
	if cancel(name, model, env) then
		return heiko.reply("Cancelled `" .. name .. "`.", { name = name, cancelled = true })
	end
	return heiko.reply("Nothing is scheduled as `" .. name .. "`.", { name = name, cancelled = false })
end

-- Each tool's step (ADR 0064): the wake-up's name, what came of the
-- call, and the note or the list under it.
local steps = {}

function steps.schedule(input)
	local made = input.result
	return {
		subject = made.name,
		receipt = { ui.receipt.stamp(made.replaced and "replaced" or "scheduled", "good"), ui.receipt.measure(made.at) },
		body = ui.form.record({ { key = "note", value = made.note } }),
	}
end

function steps.scheduled(input)
	local list = input.result.waiting
	if #list == 0 then
		return { receipt = { ui.receipt.measure("nothing scheduled") } }
	end
	return { receipt = { ui.receipt.count(#list, "wake-up") }, body = ui.form.record(list) }
end

function steps.unschedule(input)
	local done = input.result
	return {
		subject = done.name,
		receipt = { done.cancelled and ui.receipt.stamp("cancelled", "good") or ui.receipt.measure("not scheduled") },
	}
end

-- The quick times and the typed one, then the form's own buttons.
local function times(action, args, label)
	local quick = {}
	for _, choice in ipairs(wake.QUICK) do
		local with = table.clone(args or {})
		with.seconds = choice.seconds
		table.insert(quick, ui.button(choice.label, action, with, "plain", nil, "small"))
	end
	return {
		ui.row(quick),
		ui.input(wake.WHEN_INPUT, { placeholder = "or 2h, or 2026-10-13 09:00" }),
		ui.row({
			ui.button(label, action, args, "primary", nil, "small"),
			ui.button("Cancel", "close_form", nil, "ghost", nil, "small"),
		}),
	}
end

-- One wake-up: its name, who made it, when it comes due, and the ways to
-- move or cancel it; under them its note, dimmed; while the person moves
-- it, the times to move it to.
local function row(one, moving)
	local head = { ui.mono(one.name) }
	if one.by == "you" then
		table.insert(head, ui.toned("by you", "neutral"))
	end
	table.insert(head, ui.spacer())
	local due = one.due or (type(one.at) == "number" and string.sub(rfc3339.format(one.at), 1, 16) or "")
	table.insert(head, ui.toned(due, "neutral", true))
	local children = { ui.row(head), ui.toned(one.note, "neutral") }
	if not moving then
		table.insert(
			children,
			ui.row({
				ui.button("Reschedule", "reschedule_open", { name = one.name }, "ghost", nil, "small"),
				ui.button("Cancel", "cancel", { name = one.name }, "ghost", nil, "small"),
			})
		)
	else
		for _, piece in ipairs(times("reschedule", { name = one.name }, "Move")) do
			table.insert(children, piece)
		end
	end
	return ui.stack(children)
end

-- The person's form for a new follow-up: its note, then when.
local function form()
	local children = {
		ui.input(wake.NOTE_INPUT, { multiline = true, placeholder = "What should this chat look at then?" }),
	}
	for _, piece in ipairs(times("create", nil, "Schedule")) do
		table.insert(children, piece)
	end
	return ui.stack(children)
end

-- The message a chat woke on: each wake-up that came due, the time it
-- was for beside its name, that it was scheduled and for which day, and
-- its note under them.
local function card(woken)
	local blocks = {}
	for index, one in ipairs(woken) do
		if index > 1 then
			table.insert(blocks, ui.rule())
		end
		local day, time = string.match(one.due, "^(.-)%s*(%d+:%d+)$")
		local said = "scheduled"
		if day ~= nil and day ~= "" then
			said ..= " · " .. day
		end
		table.insert(
			blocks,
			ui.row({
				ui.num(time or one.due),
				ui.stack({
					ui.row({ ui.rich("**" .. one.name .. "**"), ui.spacer(), ui.toned(said, "neutral", true) }),
					ui.text(one.note),
				}),
			})
		)
	end
	return ui.stack(blocks)
end

-- Wakes each chat in `store` that has something due at `now` and may
-- take a turn: `model.retry` says when a chat whose turn did not start
-- is tried again. It is read again after each wake, which another step
-- may have changed meanwhile.
local function wake_due(store, now, model)
	local due, runs = {}, {}
	local retry = model.retry or {}
	for _, item in ipairs(store.list("wake/")) do
		local one = item.value
		if one.at <= now and (retry[one.run] or 0) <= now then
			if due[one.run] == nil then
				due[one.run] = {}
				table.insert(runs, one.run)
			end
			table.insert(due[one.run], one)
		end
	end
	table.sort(runs)
	for _, run in ipairs(runs) do
		local list = wake.sort(due[run])
		local woken = {}
		for _, one in ipairs(list) do
			table.insert(woken, { name = one.name, due = local_time(one.at), note = one.note })
		end
		local ok, answer = heiko.try(cmd.chats.wake(run, wake.message(woken)))
		model.retry = model.retry or {}
		if not ok then
			heiko.log("could not wake " .. run .. ": " .. tostring(answer))
			model.retry[run] = now + wake.RETRY
		elseif answer == "started" then
			model.retry[run] = nil
			for _, one in ipairs(list) do
				-- One scheduled again meanwhile stays (atomic CAS).
				local key = wake.key(run, one.name)
				store.commit({ expect = { [key] = one }, delete = array({ key }) })
			end
		elseif answer == "gone" then
			-- A chat that landed or was dropped takes no turn, and what it
			-- had waiting goes.
			model.retry[run] = nil
			for _, item in ipairs(store.list(wake.prefix(run))) do
				store.delete(item.key)
			end
		end
	end
end

return heiko.plugin({
	uses = { store = true, chats = true },
	-- The person's form's inputs reach its actions as `args.drafts`.
	drafts = { wake.NOTE_INPUT, wake.WHEN_INPUT },

	tools = {
		schedule = {
			kind = "change",
			description = "Wake this chat later, once, with a note to yourself for then: `in` a while, or `on` a local date and time. When it comes, this chat takes a turn whose message is your note, after any turn going ends. Use it when work waits on something: a review, a release, a long build. Scheduling a name again replaces it. The person sees what you scheduled beside the chat and may cancel it.",
			parameters = {
				type = "object",
				properties = {
					name = {
						type = "string",
						description = "Lower-case letters, digits, `-` and `_`: `recheck-pr-412`.",
					},
					note = {
						type = "string",
						description = "What to do then, for you to read when it comes.",
					},
					["in"] = { type = "string", description = "After this long: `90m`, `2h`, `3d`." },
					on = { type = "string", description = "At this local date and time: `2026-10-13 09:00`." },
				},
				required = { "name", "note" },
				additionalProperties = false,
			},
			call = schedule,
			subject = "name",
			step = steps.schedule,
		},
		scheduled = {
			kind = "look",
			description = "What this chat has scheduled with `schedule` that is still to come, soonest first, and the host's local time now. Look before you schedule something again.",
			parameters = { type = "object", properties = {}, additionalProperties = false },
			call = scheduled,
			step = steps.scheduled,
		},
		unschedule = {
			kind = "change",
			description = "Cancel what this chat scheduled as `name`.",
			parameters = {
				type = "object",
				properties = { name = { type = "string" } },
				required = { "name" },
				additionalProperties = false,
			},
			call = unschedule,
			subject = "name",
			step = steps.unschedule,
		},
	},

	-- Each turn: what the chat has waiting, as the store has it now, and
	-- the card of the message it woke on, if it did.
	start = function(plan, model, env)
		local woken = type(plan.input) == "string" and wake.parse(plan.input) or nil
		refresh(model, env, woken)
		if woken ~= nil then
			model.cards = model.cards or {}
			model.cards[plan.input] = woken
		end
		return nil
	end,

	-- The person's own follow-ups: a new one from the form, one moved to
	-- another time, one cancelled.
	actions = {
		cancel = function(args, model, env)
			if model.rescheduling == args.name then
				model.rescheduling = nil
			end
			if not cancel(args.name, model, env) then
				error("Nothing is scheduled as " .. tostring(args.name) .. " in this chat", 0)
			end
		end,
		compose = function(_, model, env)
			if env.run.kind == "sub_agent" then
				return nil
			end
			model.composing = true
			model.rescheduling = nil
			return nil
		end,
		create = create,
		reschedule_open = function(args, model, env)
			local one = heiko.store.get(wake.key(env.run.id, tostring(args.name)))
			if one == nil then
				return nil
			end
			model.rescheduling = one.name
			model.composing = nil
			heiko.give(heiko.cmd.interface("draft", { id = wake.WHEN_INPUT, text = local_time(one.at) }))
			return nil
		end,
		reschedule = reschedule,
		close_form = function(_, model)
			model.composing = nil
			model.rescheduling = nil
			clear_inputs()
			return nil
		end,
	},

	-- Each second, every chat with a wake-up due takes a turn of heiko's on
	-- the notes of all that came due, unless a turn of it is going: then
	-- they wait for it to end.
	jobs = {
		wake = {
			every = 1,
			label = "Waking chats",
			run = function(_, model, env)
				local now = env.now.unix
				local retry = model.retry or {}
				for run, at in pairs(retry) do
					if at <= now then
						retry[run] = nil
					end
				end
				model.retry = retry
				for _, project in ipairs(heiko.store.projects()) do
					wake_due(heiko.store.of(project), now, model)
				end
			end,
		},
	},

	-- What the chat has waiting, in its inspector, with a way to cancel
	-- each; and the messages it woke on, each wake-up's time a figure.
	view = function(state, env)
		local view = {}
		local list = state.waiting or {}
		local own = env.run.kind ~= "sub_agent"
		if #list > 0 or state.composing then
			-- Its section's head, with how many wait and a way to add one,
			-- over the form while it is open, then a ruled row each.
			local actions = {}
			if own and not state.composing then
				table.insert(actions, ui.button("Schedule", "compose", nil, "ghost", nil, "small"))
			end
			local rows = { ui.header("Follow-ups", { meta = #list, actions = actions }) }
			if state.composing then
				table.insert(rows, form())
			end
			for index, one in ipairs(list) do
				if index > 1 or state.composing then
					table.insert(rows, ui.rule())
				end
				table.insert(rows, row(one, state.rescheduling == one.name))
			end
			view.inspector = ui.stack(rows)
		elseif own then
			view.inspector = ui.row({
				ui.toned("No follow-ups", "neutral"),
				ui.spacer(),
				ui.button("Schedule a follow-up", "compose", nil, "ghost", nil, "small"),
			})
		end
		if state.cards ~= nil and next(state.cards) ~= nil then
			view.messages = {}
			for text, woken in pairs(state.cards) do
				view.messages[text] = card(woken)
			end
		end
		return view
	end,
})
