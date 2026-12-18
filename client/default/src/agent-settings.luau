--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

local function should_stack(row: heiko.AgentSettingsRow, compact: boolean): boolean
	if row.field == "model" then
		return true
	end
	if compact then
		for _, choice in row.choices do
			if #choice.label > 16 then
				return true
			end
		end
	end
	return false
end

local function render_choice(
	field: heiko.AgentSettingsField,
	choice: heiko.AgentSettingsChoice
): heiko.Piece
	local caption = if choice.active then "✓ " .. choice.label else choice.label
	return ui.style(
		ui.button(
			caption,
			{ kind = "agent_settings_select", field = field, choice_id = choice.id },
			"agent-settings-" .. field .. "-" .. choice.id
		),
		{ selected = choice.active, accessible_name = caption }
	)
end

local function render_choices(
	row: heiko.AgentSettingsRow,
	compact: boolean
): heiko.Piece
	local buttons: { heiko.Piece } = {}
	for _, choice in row.choices do
		table.insert(buttons, render_choice(row.field, choice))
	end

	if should_stack(row, compact) then
		return kit.stack(buttons, "small")
	end
	if compact and #buttons > 3 then
		return kit.stack(kit.chunk_rows(buttons, 3, "small"), "small")
	end
	return kit.row(buttons, "small")
end

local function render_row(
	row: heiko.AgentSettingsRow,
	compact: boolean
): heiko.Piece
	return kit.stack({
		kit.body(row.label),
		render_choices(row, compact),
		kit.caption(row.caption, "neutral"),
	}, "small")
end

local function render(
	view: heiko.AgentSettings,
	window: heiko.Window,
	_nav: heiko.Navigation
): heiko.Piece
	local data: any = if window ~= nil and (window :: any).state ~= nil and (window :: any).state.agent_settings ~= nil
		then (window :: any).state.agent_settings
		else view
	local compact = window.viewport.width < 720
	local items: { heiko.Piece } = {}
	local err = kit.non_empty(data.error)
	if err then
		table.insert(items, ui.style(ui.text(err), { tone = "bad" }))
	end
	for _, row in data.rows do
		table.insert(items, render_row(row, compact))
	end
	return ui.with_header(kit.heading("Agents"), kit.stack(items, "normal"))
end

return table.freeze({ render = render })
