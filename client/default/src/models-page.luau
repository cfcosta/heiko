--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local registry = require("./ui-registry")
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

local function map_select_options(
	raw_options: { PickerOption },
	key_prefix: string,
	make_action: (option: PickerOption) -> heiko.Action
): { kit.SelectOption }
	local out: { kit.SelectOption } = {}
	for index, option in raw_options do
		local key = key_prefix .. "-" .. tostring(index) .. "-" .. option.kind
		if option.model ~= nil then
			key ..= "-" .. option.model
		end
		table.insert(out, {
			key = key,
			label = option.label,
			detail = option.detail,
			selected = option.selected == true,
			action = make_action(option),
		})
	end
	return out
end

local function render_app_and_plugin_models(models: ModelsPageView, compact: boolean): heiko.Piece?
	local app_model = models.app_model
	if app_model == nil then
		return nil
	end
	local items: { heiko.Piece } = {
		kit.heading("App & plugin models"),
		kit.select({
			title = "App / background model",
			description = "Used by background jobs and plugins unless overridden",
			current_label = app_model.current_label,
			open = app_model.open == true,
			toggle_action = kit.dispatch({ kind = "models_toggle_selector", target = "app" }),
			key = "app",
			compact = compact,
			options = map_select_options(app_model.options, "app", function(option: PickerOption): heiko.Action
				return kit.dispatch({
					kind = "models_set_app_model",
					choice = option.kind,
					model = option.model,
				})
			end),
		}),
	}
	local plugins = models.plugin_models
	if plugins ~= nil and #plugins > 0 then
		for _, plugin_sel in plugins do
			local target = "plugin:" .. plugin_sel.plugin
			table.insert(
				items,
				kit.select({
					title = plugin_sel.title,
					description = plugin_sel.plugin,
					current_label = plugin_sel.current_label,
					open = plugin_sel.open == true,
					toggle_action = kit.dispatch({ kind = "models_toggle_selector", target = target }),
					key = target,
					compact = compact,
					options = map_select_options(plugin_sel.options, target, function(option: PickerOption): heiko.Action
						return kit.dispatch({
							kind = "models_set_plugin_model",
							plugin = plugin_sel.plugin,
							choice = option.kind,
							model = option.model,
						})
					end),
				})
			)
		end
	end
	return kit.card({ kit.stack(items, "small") })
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
			table.insert(account_pieces, native_accounts)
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
