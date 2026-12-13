-- Bounded model, effort, and conditional speed pickers for one composer.
local heiko = require("heiko")
local ui = heiko.ui

export type ModelOption = {
	read id: string,
	read provider: string,
	read active: boolean,
}

export type EffortOption = {
	read id: string,
	read label: string,
	read active: boolean,
}

export type SpeedOption = {
	read id: string,
	read label: string,
	read detail: string,
	read active: boolean,
}

export type OpenMenu = "none" | "model" | "effort" | "speed"
export type Menu = "model" | "effort" | "speed"

export type Action =
	| { read kind: "toggle", read menu: Menu }
	| { read kind: "select_model", read id: string, read provider: string }
	| { read kind: "select_effort", read effort: string }
	| { read kind: "select_speed", read speed: string }
	| { read kind: "close" }

export type View = {
	read revision: string,
	read model_label: string,
	read effort_label: string,
	read speed_label: string?,
	read show_speed: boolean,
	read open: OpenMenu,
	read models: { read [number]: ModelOption },
	read efforts: { read [number]: EffortOption },
	read speeds: { read [number]: SpeedOption },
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
