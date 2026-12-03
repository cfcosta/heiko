-- What the constitution puts in a project's inbox (ADR 0075): a final
-- answer a rule holds for the person, who sends it back or lets it
-- through. A flagged call already ran, so it stays on the rules page.
-- A run is in the inbox once: all that waits of its answers is one
-- item, under the id of the oldest, which stays while any of it waits.
local heiko = require("heiko")
local ui = heiko.ui
local rules = require("rules")

local inbox = {}

-- The answers' two ways out, by the action that carries each out.
inbox.SEND_BACK = "send_back"
inbox.LET_THROUGH = "fine"

-- `A`, `A and B`, `A, B and C`.
local function listed(names)
	if #names <= 1 then
		return names[1] or ""
	end
	return table.concat(names, ", ", 1, #names - 1) .. " and " .. names[#names]
end

-- What waits of final answers, a group a run, in the order each run's
-- first was held: `{ run, ids, rules, shown }`, `ids` the queue's keys
-- oldest first, `rules` each rule once, in the order it held, and
-- `shown` the newest answer's words. `waiting` is the review queue,
-- oldest first.
function inbox.held(waiting)
	local groups, by_run = {}, {}
	for _, item in ipairs(waiting) do
		if item.tool == nil and type(item.id) == "string" then
			local run = item.run or ""
			local group = by_run[run]
			if group == nil then
				group = { run = run, ids = {}, rules = {}, seen = {} }
				by_run[run] = group
				table.insert(groups, group)
			end
			table.insert(group.ids, item.id)
			if item.rule ~= nil and not group.seen[item.rule] then
				group.seen[item.rule] = true
				table.insert(group.rules, item.rule)
			end
			group.shown = item.shown or ""
		end
	end
	for _, group in ipairs(groups) do
		group.seen = nil
	end
	return groups
end

-- What the model reads when the person sends an answer back for the
-- rule `id`, whose words are `text` (nil once the rule is gone).
function inbox.reason(id, text)
	local rule = "rule " .. id
	if text ~= nil then
		rule ..= ' ("' .. text .. '")'
	end
	return "Your answer breaks " .. rule .. ". Revise it so it follows the rule, then answer again."
end

-- What an item shows beside the list: each rule that holds the answer,
-- its name and its words, on a card; then the answer's words.
function inbox.detail(group, constitution)
	local held = {}
	for _, id in ipairs(group.rules) do
		local rule = constitution and rules.find(constitution, id)
		table.insert(held, ui.change(rule and rule.text or "This rule was removed.", { id = id, named = true }))
	end
	return ui.stack({ ui.card(held), ui.say(group.shown) })
end

-- The project's items: one for each run with a final answer held.
-- `constitution` is its rules, nil when they cannot be read.
function inbox.items(waiting, constitution)
	local items = array({})
	for _, group in ipairs(inbox.held(waiting)) do
		local many = #group.rules > 1
		table.insert(items, {
			id = group.ids[1],
			icon = "shield",
			title = "Constitution",
			line = (many and "Rules " or "Rule ") .. listed(group.rules) .. (many and " hold" or " holds") .. " a final answer",
			run = group.run ~= "" and group.run or nil,
			detail = inbox.detail(group, constitution),
			prompt = "This final answer is held",
			actions = {
				{
					label = "Send it back",
					action = inbox.SEND_BACK,
					args = { ids = group.ids },
					primary = true,
					said = "You sent it back",
				},
				{ label = "Let it through", action = inbox.LET_THROUGH, args = { ids = group.ids }, said = "You let it through" },
			},
			open = { label = "All rules", page = "rules" },
		})
	end
	return items
end

return inbox
