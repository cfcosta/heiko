--!strict

local heiko = require("heiko")
local ui = heiko.ui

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
	choice: heiko.AgentSettingsChoice,
	nav: heiko.Navigation
): heiko.Piece
	local caption = if choice.active then "✓ " .. choice.label else choice.label
	return ui.style(
		ui.button(
			caption,
			nav.agent_settings({
				kind = "select",
				field = field,
				choice_id = choice.id,
			}),
			"agent-settings-" .. field .. "-" .. choice.id
		),
		{
			selected = choice.active,
			accessible_name = caption,
		}
	)
end

local function render_choices(
	row: heiko.AgentSettingsRow,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local buttons: { heiko.Piece } = {}
	for _, choice in row.choices do
		table.insert(buttons, render_choice(row.field, choice, nav))
	end

	if should_stack(row, compact) then
		return ui.style(ui.stack(buttons), { spacing = "small" })
	end

	if compact and #buttons > 3 then
		local lines: { heiko.Piece } = {}
		local current: { heiko.Piece } = {}
		for _, button in buttons do
			table.insert(current, button)
			if #current == 3 then
				table.insert(lines, ui.style(ui.row(current), { spacing = "small" }))
				current = {}
			end
		end
		if #current > 0 then
			table.insert(lines, ui.style(ui.row(current), { spacing = "small" }))
		end
		return ui.style(ui.stack(lines), { spacing = "small" })
	end

	return ui.style(ui.row(buttons), { spacing = "small" })
end

local function render_row(
	row: heiko.AgentSettingsRow,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	return ui.style(
		ui.stack({
			ui.style(ui.text(row.label), { text = "body" }),
			render_choices(row, compact, nav),
			ui.style(ui.text(row.caption), { text = "caption", tone = "neutral" }),
		}),
		{ spacing = "small" }
	)
end

local function render(
	view: heiko.AgentSettings,
	window: heiko.Window,
	nav: heiko.Navigation
): heiko.Piece
	local compact = window.viewport.width < 720
	local header = ui.style(ui.text("Agents"), { text = "heading" })

	local items: { heiko.Piece } = {}
	if view.error and view.error ~= "" then
		table.insert(items, ui.style(ui.text(view.error), { tone = "bad" }))
	end
	for _, row in view.rows do
		table.insert(items, render_row(row, compact, nav))
	end

	return ui.with_header(header, ui.style(ui.stack(items), { spacing = "normal" }))
end

return table.freeze({ render = render })
