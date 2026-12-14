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

export type Action =
	{ kind: "toggle", menu: Menu }
	| { kind: "select_model", id: string, provider: string }
	| { kind: "select_effort", effort: string }
	| { kind: "select_speed", speed: string }
	| { kind: "close" }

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

type BindAction = (action: Action) -> heiko.Action

local function render_model_menu(view: View, bind: BindAction): heiko.Piece?
	if view.open ~= "model" or #view.models == 0 then
		return nil
	end
	local items: { heiko.Piece } = {}
	for _, option in ipairs(view.models) do
		local label = if option.provider ~= "" then option.id .. " · " .. option.provider else option.id
		table.insert(
			items,
			ui.style(
				ui.button(
					label,
					bind({ kind = "select_model", id = option.id, provider = option.provider }),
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

local function render_effort_menu(view: View, bind: BindAction): heiko.Piece?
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
					bind({ kind = "select_effort", effort = option.id }),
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

local function render_speed_menu(view: View, bind: BindAction): heiko.Piece?
	if not view.show_speed or view.open ~= "speed" or #view.speeds == 0 then
		return nil
	end
	local items: { heiko.Piece } = {}
	for _, option in ipairs(view.speeds) do
		local label = if option.detail ~= "" then option.label .. " · " .. option.detail else option.label
		table.insert(
			items,
			ui.style(
				ui.button(
					label,
					bind({ kind = "select_speed", speed = option.id }),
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

local function render_triggers(view: View, bind: BindAction, compact: boolean): heiko.Piece
	local controls: { heiko.Piece } = {
		ui.style(
			ui.button(
				view.model_label,
				bind({ kind = "toggle", menu = "model" }),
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
				bind({ kind = "toggle", menu = "effort" }),
				"composer-effort-picker"
			),
			{
				accessible_name = view.effort_label,
				selected = view.open == "effort",
			}
		),
	}

	if view.show_speed then
		local speed_label = view.speed_label or "Standard"
		table.insert(
			controls,
			ui.style(
				ui.button(
					speed_label,
					bind({ kind = "toggle", menu = "speed" }),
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

local function render(view: View, bind: BindAction, compact: boolean): heiko.Piece
	local popover: heiko.Piece? = render_model_menu(view, bind)
		or render_effort_menu(view, bind)
		or render_speed_menu(view, bind)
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
