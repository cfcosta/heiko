-- heiko-agents-tools (ADR 0037, ADR 0071): the seven tools exposed only
-- inside autonomous-agent repositories (`repo_kinds = { "agent" }`):
-- `notify`, `ask`, `pending_asks`, `agent_send`, `schedule`, `scheduled`,
-- and `unschedule`.
local heiko = require("heiko")
local cmd = heiko.cmd

local function first_line(text)
	if type(text) ~= "string" then
		return ""
	end
	return string.match(text, "^([^\r\n]*)") or ""
end

local function require_string(args, key)
	local val = heiko.values.opt(args and args[key])
	if type(val) ~= "string" then
		error("`" .. key .. "` must be a string", 0)
	end
	return val
end

return heiko.plugin({
	repo_kinds = { "agent" },
	uses = { agents = true },

	-- Reads what woke the run so `agent_send` advances the hop count;
	-- preserves fail-closed errors if `heiko.agent-policy` is unavailable.
	start = function(input, model)
		local ok, res = pcall(heiko.await, cmd.agents.hops_of(input and input.input or ""))
		if ok and type(res) == "table" and type(res.hops) == "number" then
			model.hops = res.hops
			model.hops_err = nil
		else
			model.hops = nil
			model.hops_err = tostring(res)
		end
		return nil
	end,

	tools = {
		notify = {
			description = "Leave the person a note: something they should know, found while "
				.. "they were away. It shows on your page and in their sidebar, and "
				.. "as a notification on their desktop and phone, until they dismiss "
				.. "it. Say it in a sentence or two; use it for what matters, not for "
				.. "every step.",
			parameters = {
				type = "object",
				properties = {
					text = { type = "string", description = "The note." },
				},
				required = { "text" },
				additionalProperties = false,
			},
			call = function(args)
				local text = require_string(args, "text")
				heiko.await(cmd.agents.notify({ text = text }))
				return "Left for the person."
			end,
		},

		ask = {
			description = "Ask the person something only they can decide. It does not wait: "
				.. "the question shows on your page and as a notification, and their "
				.. "answer reaches you later as an event (`ask · answer`, with the "
				.. "question and the answer), in a turn of its own. Offer `choices` "
				.. "when the answer is one of a few; leave them out for any answer. "
				.. "Go on with what does not depend on it, or end your turn.",
			parameters = {
				type = "object",
				properties = {
					question = { type = "string" },
					choices = {
						type = "array",
						items = { type = "string" },
						description = "The answers to offer, if it is one of a few.",
					},
				},
				required = { "question" },
				additionalProperties = false,
			},
			call = function(args)
				local question = require_string(args, "question")
				local existing = heiko.await(cmd.agents.asked({ question = question }))
				local existing_id = type(existing) == "table" and heiko.values.opt(existing.id) or nil
				if type(existing_id) == "string" and existing_id ~= "" then
					return "You asked this already ("
						.. existing_id
						.. "); it still waits for the person. Their answer comes as an event `ask · answer · "
						.. existing_id
						.. "`."
				end
				local raw_choices = heiko.values.opt(args and args.choices)
				local choices = array({})
				if type(raw_choices) == "table" then
					for _, c in ipairs(raw_choices) do
						if type(c) ~= "string" then
							error("`choices` entries must be strings", 0)
						end
						table.insert(choices, c)
					end
				elseif raw_choices ~= nil then
					error("`choices` must be an array of strings", 0)
				end
				local res = heiko.await(cmd.agents.ask({ question = question, choices = choices }))
				local id = tostring(res and res.id or "")
				return "Asked. The answer comes as an event `ask · answer · " .. id .. "`."
			end,
		},

		pending_asks = {
			description = "What you left the person that they have not dealt with yet: your "
				.. "questions still waiting for an answer, and your notes they have "
				.. "not dismissed. Look before you ask or tell them something again.",
			parameters = {
				type = "object",
				properties = {},
				additionalProperties = false,
			},
			call = function()
				local waiting = heiko.await(cmd.agents.waiting({}))
				if type(waiting) ~= "table" or #waiting == 0 then
					return "Nothing waits for the person."
				end
				local lines = {}
				for _, notice in ipairs(waiting) do
					local choices = heiko.values.opt(notice.choices)
					if type(choices) == "table" then
						if #choices > 0 then
							table.insert(
								lines,
								"- "
									.. tostring(notice.id)
									.. " · question · "
									.. tostring(notice.text)
									.. " (choices: "
									.. table.concat(choices, " / ")
									.. ")"
							)
						else
							table.insert(
								lines,
								"- " .. tostring(notice.id) .. " · question · " .. tostring(notice.text)
							)
						end
					else
						table.insert(lines, "- " .. tostring(notice.id) .. " · note · " .. tostring(notice.text))
					end
				end
				return table.concat(lines, "\n")
			end,
		},

		agent_send = {
			description = "Send another agent a message. It reaches that agent as a `message` "
				.. "event, with the others in its next turn, under its own daily cap; "
				.. "only an agent whose src/agent.luau declares a `message = true` trigger "
				.. "hears messages. A chain of messages between agents that nothing "
				.. "else wakes stops after a few hops: do not use messages to keep "
				.. "each other going.",
			parameters = {
				type = "object",
				properties = {
					to = { type = "string", description = "The agent's name." },
					text = { type = "string" },
				},
				required = { "to", "text" },
				additionalProperties = false,
			},
			call = function(args, model)
				local to = require_string(args, "to")
				local text = require_string(args, "text")
				if model.hops_err ~= nil then
					error(model.hops_err, 0)
				end
				heiko.await(cmd.agents.send({
					to = to,
					text = text,
					hops = model.hops or 1,
				}))
				return "Sent to " .. to .. "."
			end,
		},

		schedule = {
			description = "Wake yourself later, with a note to yourself for then: once (`in` "
				.. "a while, or `on` a local date and time), or again and again "
				.. "(`every` interval, or `at` a local time on some `days`). It "
				.. "reaches you as an event from the trigger `name`, of kind "
				.. "`scheduled`, with your note. Scheduling a name again replaces it. "
				.. "Use it for what comes up: following something up, checking back, "
				.. "a routine you took on. What should always wake you belongs in "
				.. "src/agent.luau. The person sees what you scheduled on your page and "
				.. "may cancel it.",
			parameters = {
				type = "object",
				properties = {
					name = {
						type = "string",
						description = "Lower-case letters, digits, `-` and `_`: `check-pr-412`.",
					},
					note = {
						type = "string",
						description = "What to do then, for you to read when it comes.",
					},
					["in"] = {
						type = "string",
						description = "Once, after this long: `90m`, `2h`, `3d`.",
					},
					on = {
						type = "string",
						description = "Once, at this local date and time: `2026-10-13 09:00`.",
					},
					every = {
						type = "string",
						description = "Again and again, every interval: `15m`, `6h`.",
					},
					at = {
						type = "string",
						description = "Again and again, at this local time: `09:00`.",
					},
					days = {
						type = "array",
						items = {
							enum = { "Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun" },
						},
						description = "With `at`, the days; none is every day.",
					},
				},
				required = { "name", "note" },
				additionalProperties = false,
			},
			call = function(args)
				local made = heiko.await(cmd.agents.schedule({ plan = args }))
				local verb = made.replaced and "Replaced" or "Scheduled"
				return verb
					.. " `"
					.. tostring(made.name)
					.. "`: "
					.. tostring(made.label)
					.. ", next "
					.. tostring(made.next_local)
					.. ". It comes as an event `"
					.. tostring(made.name)
					.. " · scheduled`."
			end,
		},

		scheduled = {
			description = "What you scheduled for yourself with `schedule` that is still to "
				.. "come, soonest first, and the host's local time now. Look before "
				.. "you schedule something again.",
			parameters = {
				type = "object",
				properties = {},
				additionalProperties = false,
			},
			call = function()
				local res = heiko.await(cmd.agents.scheduled({}))
				local now = tostring(res and res.now_local or "")
				local items = res and res.items or {}
				if #items == 0 then
					return "It is " .. now .. ". Nothing is scheduled."
				end
				local lines = {
					"It is "
						.. now
						.. ". "
						.. tostring(#items)
						.. " of the "
						.. tostring(res.max_scheduled or 100)
						.. " you may have:",
				}
				for _, item in ipairs(items) do
					table.insert(
						lines,
						"- "
							.. tostring(item.name)
							.. " · "
							.. tostring(item.label)
							.. " · next "
							.. tostring(item.next_local)
							.. " · "
							.. first_line(item.note)
					)
				end
				return table.concat(lines, "\n")
			end,
		},

		unschedule = {
			description = "Cancel what you scheduled for yourself as `name`.",
			parameters = {
				type = "object",
				properties = {
					name = { type = "string" },
				},
				required = { "name" },
				additionalProperties = false,
			},
			call = function(args)
				local name = require_string(args, "name")
				local res = heiko.await(cmd.agents.unschedule({ name = name }))
				if type(res) == "table" and res.removed then
					return "Cancelled `" .. name .. "`."
				end
				return "Nothing is scheduled as `" .. name .. "`."
			end,
		},
	},
})
