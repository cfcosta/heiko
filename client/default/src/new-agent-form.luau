--!strict

local heiko = require("@heiko")
local state = require("./new-agent-state")
local ui = heiko.ui
local kit = require("./ui-kit")
type Controls = {
	cancel: () -> heiko.Action,
	start: () -> heiko.Action,
	select: (kind: heiko.AgentFormAction) -> heiko.Action,
}

local caps = {
	{ id = "250000", label = "250k" },
	{ id = "500000", label = "500k" },
	{ id = "1000000", label = "1M" },
	{ id = "2000000", label = "2M" },
	{ id = "5000000", label = "5M" },
}
local windows = {
	{ id = "10", label = "10 s" },
	{ id = "30", label = "30 s" },
	{ id = "60", label = "1 min" },
	{ id = "300", label = "5 min" },
}
local articles: { [string]: boolean? } = {
	a = true, an = true, the = true, to = true, of = true, on = true,
	my = true, me = true, it = true, every = true, each = true, when = true,
	["and"] = true, ["or"] = true, ["for"] = true, ["in"] = true,
}
table.freeze(articles)

local function trim(input: string): string
	return (string.gsub(input, "^%s*(.-)%s*$", "%1"))
end

local function valid_name(name: string): boolean
	return #name <= 40 and string.match(name, "^[a-z][a-z0-9%-]*$") ~= nil
end

local function suggest(purpose: string): string
	local words: { string } = {}
	for word in string.gmatch(string.lower(purpose), "[a-z0-9]+") do
		if not articles[word] then
			table.insert(words, word)
			if #words == 3 then
				break
			end
		end
	end
	local name = string.gsub(string.sub(table.concat(words, "-"), 1, 40), "%-+$", "")
	return if valid_name(name) then name else "agent"
end

local function name_for(name: string, purpose: string): string
	local typed = trim(name)
	if typed ~= "" then
		return typed
	end
	return if trim(purpose) == "" then "" else suggest(purpose)
end

local messages: { [string]: string? } = {
	pending = "Starting it…",
	waiting_for_chat = "Waiting for its conversation…",
	rejected = "The agent could not be started.",
	needs_review = "Check the result on the computer before trying again.",
}

local function add_choice(
	children: { heiko.Piece },
	controls: Controls,
	action: heiko.AgentFormAction,
	value: string,
	label: string,
	selected: boolean
)
	local caption = if selected then "✓ " .. label else label
	local control = ui.button(caption, controls.select(action), "new-agent-" .. action.kind .. "-" .. value)
	if action.kind == "server" then
		control = ui.style(control, { accessible_name = caption })
	end
	table.insert(children, control)
end

local function render(form: heiko.AgentForm, controls: Controls): heiko.Piece
	local children: { heiko.Piece } = { kit.heading("New agent") }
	local name = form.candidate_name
	local valid = valid_name(name)
	table.insert(children, ui.text("Name"))
	table.insert(children, ui.input("new-agent-name", "Name", "name"))
	if trim(form.name) == "" and name ~= "" then
		table.insert(children, ui.text("Left empty, it is named " .. name .. "."))
	elseif name ~= "" and not valid then
		table.insert(children, ui.text("Lower-case letters, digits and dashes, starting with a letter."))
	end
	if form.name_taken and (form.phase == "editing" or form.phase == "rejected") then
		table.insert(children, ui.text("An agent has this name already."))
	end
	table.insert(children, ui.text("What it should do"))
	table.insert(children, ui.input("new-agent-purpose", "What it should do", "purpose"))

	local message = messages[form.phase]
	if message then
		table.insert(children, ui.text(message))
	end
	local actions: { heiko.Piece } = { ui.button("Cancel", controls.cancel(), "new-agent-cancel") }
	if not form.connected then
		table.insert(children, ui.text("Connect to the computer to start an agent."))
	elseif not form.model_unavailable and (form.phase == "editing" or form.phase == "rejected") and valid and not form.name_taken and trim(form.purpose) ~= "" then
		local caption = if form.phase == "rejected" then "Try again" else "Start it"
		table.insert(actions, ui.button(caption, controls.start(), "new-agent-start"))
	end
	table.insert(children, ui.row(actions))

	table.insert(children, ui.text("Model"))
	if form.model_unavailable then
		table.insert(children, ui.text("The selected model ID is too long for this picker. Choose another model or change the default on the computer."))
	end
	for _, model in form.models do
		add_choice(children, controls, { kind = "model", id = model }, model, model, form.model == model)
	end
	table.insert(children, ui.text("Most it may use a day"))
	local cap_choices: { heiko.Piece } = {}
	for _, cap in caps do
		add_choice(cap_choices, controls, { kind = "cap", value = cap.id }, cap.id, cap.label, form.daily_cap == cap.id)
	end
	table.insert(children, ui.row(cap_choices))
	table.insert(children, ui.text("Gather events for"))
	local window_choices: { heiko.Piece } = {}
	for _, window in windows do
		add_choice(window_choices, controls, { kind = "window", value = window.id }, window.id, window.label, form.window_secs == window.id)
	end
	table.insert(children, ui.row(window_choices))
	if #form.servers > 0 then
		table.insert(children, ui.text("MCP servers it starts with"))
		local selected: { [string]: boolean? } = {}
		for _, name in form.selected_servers do
			selected[name] = true
		end
		for _, server in form.servers do
			add_choice(children, controls, { kind = "server", name = server }, server, server, selected[server] == true)
		end
	end

	return ui.stack(children)
end

return table.freeze({ render = render, name_for = name_for, state = state })
