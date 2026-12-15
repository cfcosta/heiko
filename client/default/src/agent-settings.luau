--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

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
			nav.agent_settings({ kind = "select", field = field, choice_id = choice.id }),
			"agent-settings-" .. field .. "-" .. choice.id
		),
		{ selected = choice.active, accessible_name = caption }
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
		return kit.stack(buttons, "small")
	end
	if compact and #buttons > 3 then
		return kit.stack(kit.chunk_rows(buttons, 3, "small"), "small")
	end
	return kit.row(buttons, "small")
end

local function render_row(
	row: heiko.AgentSettingsRow,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	return kit.stack({
		kit.body(row.label),
		render_choices(row, compact, nav),
		kit.caption(row.caption, "neutral"),
	}, "small")
end

local function render(
	view: heiko.AgentSettings,
	window: heiko.Window,
	nav: heiko.Navigation
): heiko.Piece
	local compact = window.viewport.width < 720
	local items: { heiko.Piece } = {}
	local err = kit.non_empty(view.error)
	if err then
		table.insert(items, ui.style(ui.text(err), { tone = "bad" }))
	end
	for _, row in view.rows do
		table.insert(items, render_row(row, compact, nav))
	end
	return ui.with_header(kit.heading("Agents"), kit.stack(items, "normal"))
end

return table.freeze({ render = render })
