--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")
local registry = require("ui-registry")
local KEY = "models-page"

export type PickerOption = {
	kind: string,
	model: string?,
	label: string,
	detail: string?,
	selected: boolean,
}

export type ModelSelector = {
	current_label: string,
	open: boolean,
	options: { PickerOption },
}

export type AppModelSelector = {
	current_label: string,
	open: boolean,
	options: { PickerOption },
}

export type PluginModelSelector = {
	plugin: string,
	title: string,
	current_label: string,
	open: boolean,
	options: { PickerOption },
}

export type ModelsPageRow = {
	id: string,
	model: string,
	label: string,
	provider: string,
	context: string?,
	active: boolean,
}

export type ModelsPageView = {
	revision: string,
	count: number,
	start: number,
	anchor_index: number?,
	rows: { ModelsPageRow },
	has_accounts: boolean,
	app_model: AppModelSelector?,
	plugin_models: { PluginModelSelector }?,
	error: string?,
}

type ModelsWindowState = {
	models_page: ModelsPageView?,
}

type WindowWithState = {
	state: ModelsWindowState?,
}

local function resolve_models(window: heiko.Window, fallback: ModelsPageView): ModelsPageView
	local state = ((window :: unknown) :: WindowWithState).state
	return if state ~= nil and state.models_page ~= nil then state.models_page else fallback
end

local function model_row(model: ModelsPageRow): heiko.Piece
	local name = model.label
	-- The name can be shared by distinct models. Identify the choice where it is activated.
	if model.model ~= model.label then
		name ..= " · " .. model.model
	end
	local choose = ui.style(
		ui.button(name, kit.dispatch({ kind = "models_select", row = model.id }), "select"),
		{ selected = model.active }
	)
	local detail = model.provider
	local context = kit.non_empty(model.context)
	if context ~= nil then
		detail = if detail == "" then context .. " context" else detail .. " · " .. context .. " context"
	end
	if model.active then
		detail = if detail == "" then "Active model" else detail .. " · Active model"
	end
	return kit.stack({ choose, kit.caption(detail) }, "none")
end

local function render_picker_options(
	options: { PickerOption },
	key_prefix: string,
	make_action: (option: PickerOption) -> heiko.Action
): heiko.Piece
	local items: { heiko.Piece } = {}
	for index, option in options do
		local label = option.label
		local detail = kit.non_empty(option.detail)
		if detail ~= nil then
			label ..= " · " .. detail
		end
		local key = key_prefix .. "-" .. tostring(index) .. "-" .. option.kind
		if option.model ~= nil then
			key ..= "-" .. option.model
		end
		table.insert(
			items,
			ui.style(
				ui.button(label, make_action(option), key),
				{
					variant = "ghost",
					selected = option.selected == true,
					accessible_name = option.label,
				}
			)
		)
	end
	return ui.style(ui.stack(items), { surface = "inset", spacing = "none" })
end

local function render_selector_row(
	title: string,
	subtitle: string?,
	target: string,
	selector: ModelSelector,
	compact: boolean,
	make_action: (option: PickerOption) -> heiko.Action
): heiko.Piece
	local trigger_label = if selector.open then selector.current_label .. " ▴" else selector.current_label .. " ▾"
	local trigger = ui.style(
		ui.button(trigger_label, kit.dispatch({ kind = "models_toggle_selector", target = target }), "toggle-" .. target),
		{
			variant = "secondary",
			selected = selector.open == true,
			accessible_name = title .. ": " .. selector.current_label,
		}
	)
	local sub = kit.non_empty(subtitle)
	local label_col: heiko.Piece = if sub ~= nil
		then ui.style(
			ui.stack({
				ui.style(ui.text(title), { text = "body" }),
				ui.style(ui.text(sub), { text = "caption" }),
			}),
			{ spacing = "none", grow = true }
		)
		else ui.style(ui.text(title), { text = "body", grow = true })
	local header = if compact
		then ui.style(ui.stack({ label_col, trigger }), { spacing = "small" })
		else ui.style(ui.row({ label_col, trigger }), { justify = "between", align = "center", spacing = "normal" })
	if selector.open and #selector.options > 0 then
		return ui.style(
			ui.stack({
				header,
				render_picker_options(selector.options, target, make_action),
			}),
			{ spacing = "small" }
		)
	end
	return header
end

local function render_app_and_plugin_models(models: ModelsPageView, compact: boolean): heiko.Piece?
	local app_model = models.app_model
	if app_model == nil then
		return nil
	end
	local items: { heiko.Piece } = {
		ui.style(ui.text("App & plugin models"), { text = "heading" }),
		render_selector_row(
			"App / background model",
			"Used by background jobs and plugins unless overridden",
			"app",
			app_model,
			compact,
			function(option: PickerOption): heiko.Action
				return kit.dispatch({
					kind = "models_set_app_model",
					choice = option.kind,
					model = option.model,
				})
			end
		),
	}
	local plugins = models.plugin_models
	if plugins ~= nil and #plugins > 0 then
		for _, plugin_sel in plugins do
			table.insert(
				items,
				render_selector_row(
					plugin_sel.title,
					plugin_sel.plugin,
					"plugin:" .. plugin_sel.plugin,
					plugin_sel,
					compact,
					function(option: PickerOption): heiko.Action
						return kit.dispatch({
							kind = "models_set_plugin_model",
							plugin = plugin_sel.plugin,
							choice = option.kind,
							model = option.model,
						})
					end
				)
			)
		end
	end
	return kit.card({ ui.style(ui.stack(items), { spacing = "small" }) })
end

local function render(models_arg: ModelsPageView, window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local models = resolve_models(window, models_arg)
	local compact = window.viewport.width < 520
	local heading = kit.page_header({
		title = "Models and accounts",
		actions = {
			kit.button("Refresh models", kit.dispatch({ kind = "models_refresh" }), "refresh", "secondary"),
		},
		error = kit.non_empty(models.error),
		compact = compact,
	})
	local body = kit.virtual_list({
		key = KEY,
		count = models.count,
		revision = models.revision,
		row_height = 60,
		start = models.start,
		rows = models.rows,
		anchor_index = models.anchor_index,
		locate = function(anchor: string): number?
			for index, row in models.rows do
				if row.id == anchor then
					return models.start + index - 1
				end
			end
			return nil
		end,
		viewport = window.virtual_lists[KEY],
		empty = ui.text("No models are available."),
		render_row = function(model: ModelsPageRow)
			return { id = model.id, content = model_row(model) }
		end,
	})
	local account_pieces: { heiko.Piece } = {}
	local slot_ctx = { navigation = nav, children = children }
	for _, piece in registry.slot("models.accounts", window, slot_ctx) do
		table.insert(account_pieces, kit.card({ piece }))
	end
	for _, piece in registry.slot("models.providers", window, slot_ctx) do
		table.insert(account_pieces, kit.card({ piece }))
	end
	if models.has_accounts then
		local native_accounts = children["native/model-accounts"]
		if native_accounts then
			table.insert(account_pieces, kit.card({ native_accounts }))
		end
	end
	local app_and_plugins = render_app_and_plugin_models(models, compact)
	if app_and_plugins then
		table.insert(account_pieces, app_and_plugins)
	end
	local accounts: heiko.Piece? = nil
	if #account_pieces == 1 then
		accounts = account_pieces[1]
	elseif #account_pieces > 1 then
		accounts = kit.stack(account_pieces, "normal")
	end
	if accounts then
		body = if window.viewport.width >= 1100 then ui.split(accounts, body, 360) else ui.with_header(accounts, body)
	end
	return ui.with_header(heading, body)
end

return table.freeze({ render = render })
