-- Bounded model, effort, and conditional speed pickers for one composer.
local heiko = require("heiko")
local ui = heiko.ui

export type ModelOption = {
	id: string,
	provider: string,
	active: boolean,
}

export type EffortOption = {
	id: string,
	label: string,
	active: boolean,
}

export type SpeedOption = {
	id: string,
	label: string,
	detail: string,
	active: boolean,
}

export type OpenMenu = "none" | "model" | "effort" | "speed"
export type Menu = "model" | "effort" | "speed"

export type View = {
	revision: string,
	model_label: string,
	effort_label: string,
	speed_label: string?,
	show_speed: boolean,
	open: OpenMenu,
	models: { [number]: ModelOption },
	efforts: { [number]: EffortOption },
	speeds: { [number]: SpeedOption },
}

local function render_model_menu(view: any): heiko.Piece?
	if view.open ~= "model" or #view.models == 0 then
		return nil
	end
	local items: { heiko.Piece } = {}
	for _, option in ipairs(view.models) do
		local label = if type(option.provider) == "string" and #option.provider > 0
			then option.id .. " · " .. option.provider
			else option.id
		table.insert(
			items,
			ui.style(
				ui.button(
					label,
					{ kind = "composer_model_select_model", id = option.id, provider = option.provider },
					"pick-model-" .. option.id
				),
				{
					accessible_name = option.id,
					selected = option.active,
				}
			)
		)
	end
	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render_effort_menu(view: any): heiko.Piece?
	if view.open ~= "effort" or #view.efforts == 0 then
		return nil
	end
	local items: { heiko.Piece } = {}
	for _, option in ipairs(view.efforts) do
		table.insert(
			items,
			ui.style(
				ui.button(
					option.label,
					{ kind = "composer_model_select_effort", effort = option.id },
					"pick-effort-" .. option.label
				),
				{
					accessible_name = option.label,
					selected = option.active,
				}
			)
		)
	end
	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render_speed_menu(view: any): heiko.Piece?
	if not view.show_speed or view.open ~= "speed" or #view.speeds == 0 then
		return nil
	end
	local items: { heiko.Piece } = {}
	for _, option in ipairs(view.speeds) do
		local label = if type(option.detail) == "string" and #option.detail > 0
			then option.label .. " · " .. option.detail
			else option.label
		table.insert(
			items,
			ui.style(
				ui.button(
					label,
					{ kind = "composer_model_select_speed", speed = option.id },
					"pick-speed-" .. option.id
				),
				{
					accessible_name = option.label,
					selected = option.active,
				}
			)
		)
	end
	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render_triggers(view: any, _bind: any?, compact: boolean): heiko.Piece
	local controls: { heiko.Piece } = {
		ui.style(
			ui.button(
				view.model_label,
				{ kind = "composer_model_toggle", menu = "model" },
				"composer-model-picker"
			),
			{
				accessible_name = view.model_label,
				selected = view.open == "model",
			}
		),
		ui.style(
			ui.button(
				view.effort_label,
				{ kind = "composer_model_toggle", menu = "effort" },
				"composer-effort-picker"
			),
			{
				accessible_name = view.effort_label,
				selected = view.open == "effort",
			}
		),
	}

	if view.show_speed then
		local speed_label = if type(view.speed_label) == "string" and #view.speed_label > 0
			then view.speed_label
			else "Standard"
		table.insert(
			controls,
			ui.style(
				ui.button(
					speed_label,
					{ kind = "composer_model_toggle", menu = "speed" },
					"composer-speed-picker"
				),
				{
					accessible_name = "Speed: " .. speed_label,
					selected = view.open == "speed",
				}
			)
		)
	end

	local spacing: "small" | "normal" = if compact then "small" else "normal"
	return ui.style(ui.row(controls), { spacing = spacing })
end

local function render(view_arg: any, bind: any?, compact: boolean, window: any?): heiko.Piece
	local view = if window and window.state and window.state.composer_model ~= nil
		then window.state.composer_model
		else view_arg
	local popover: heiko.Piece? = render_model_menu(view)
		or render_effort_menu(view)
		or render_speed_menu(view)
	local triggers = render_triggers(view, bind, compact)
	if popover ~= nil then
		return ui.style(ui.stack({ popover, triggers }), { spacing = "small" })
	end
	return triggers
end

return table.freeze({
	render = render,
	render_triggers = render_triggers,
})
