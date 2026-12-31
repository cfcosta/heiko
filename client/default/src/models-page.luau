--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local selector_ui = require("./model-selector")
local accounts = require("./accounts")
local KEY = "models-page"

local function model_row(model: heiko.ModelsPageRow, compact: boolean): heiko.Piece
	local name = model.label
	-- The name can be shared by distinct models. Identify the choice where it is activated.
	if string.lower(model.model) ~= string.lower(model.label) then
		name ..= " · " .. model.model
	end
	local detail = model.provider
	local context = kit.non_empty(model.context)
	if context ~= nil then
		detail = if detail == "" then context .. " context" else detail .. " · " .. context .. " context"
	end
	if model.active then
		detail = if detail == "" then "Active model" else detail .. " · Active model"
	end
	local choose = ui.style(
		ui.button(name, kit.dispatch({ kind = "models_select", row = model.id }), "select"),
		{ selected = model.active, grow = true }
	)
	if compact then
		return kit.stack({ kit.row({ choose }, "none"), kit.caption(detail) }, "none")
	end
	return kit.row({ choose, kit.caption(detail) }, "normal", "center")
end

-- The accounts rail stays narrow even in a wide desktop window.
-- Keep the selector below its label here and on the phone page.
local function append_selectors(cards: { heiko.Piece }, selectors: { heiko.ModelSelector })
	if #selectors == 0 then return end
	local items = { kit.heading("App & plugin models") }
	local counts: { [string]: number } = {}
	for _, selector in selectors do
		counts[selector.title] = (counts[selector.title] or 0) + 1
	end
	for _, selector in selectors do
		local title, target = selector.title, selector.target
		if target.kind == "plugin" and counts[title] > 1 then
			title ..= " · " .. target.plugin
		end
		table.insert(items, selector_ui.render(selector, { kind = "accounts", title = title }))
	end
	table.insert(cards, kit.card({ kit.stack(items, "small") }))
end

local function account_cards(window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren, native: boolean): { heiko.Piece }
	local cards: { heiko.Piece } = {}
	for _, piece in accounts.models(window, nav, children) do
		table.insert(cards, kit.card({ piece }))
	end
	if native then
		local native_accounts = children["native/model-accounts"]
		if native_accounts then
			table.insert(cards, native_accounts)
		end
	end
	return cards
end

local function render(models: heiko.ModelsPage, window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local compact = window.viewport.width < 520
	local heading = kit.page_header({
		title = "Models and accounts",
		actions = {
			kit.button("Refresh models", kit.dispatch({ kind = "models_refresh" }), "refresh", "secondary"),
		},
		error = kit.non_empty(models.error),
		compact = compact,
	})
	local narrow = window.viewport.width < 1100
	local body = kit.virtual_list({
		key = KEY,
		count = models.count,
		revision = models.revision,
		row_height = if narrow then 56 else 40,
		start = models.start,
		rows = models.rows,
		anchor_index = models.anchor_index,
		id = kit.row_id,
		viewport = window.virtual_lists[KEY],
		empty = ui.text("No models are available."),
		render_row = function(model: heiko.ModelsPageRow)
			return model_row(model, narrow)
		end,
	})
	local accounts = account_cards(window, nav, children, models.has_accounts and not models.accounts_page)
	-- Narrow windows and phones share one pane between two pages.
	-- Count native panels here and mount them only on their own page.
	local count = #accounts + models.native_accounts
	if models.accounts_page and count > 0 then
		local open = kit.between({
			kit.body(if count == 1 then "1 account or provider" else tostring(count) .. " accounts and providers"),
			kit.button("Accounts", kit.dispatch({ kind = "navigate_route", route = { route = "accounts" } }), "accounts", "secondary"),
		}, "normal", "center")
		body = ui.with_header(open, body)
	else
		append_selectors(accounts, models.selectors)
		if #accounts == 0 then return ui.with_header(heading, body) end
		local stacked: heiko.Piece = ui.style(
			{
				piece = "stack",
				key = "models-accounts",
				children = accounts,
			},
			{ spacing = "normal" }
		)
		body = ui.split(ui.with_header(kit.heading("Accounts"), stacked), body, 360)
	end
	return ui.with_header(heading, body)
end

--- The accounts page in narrow windows and on phones.
local function render_accounts(view: heiko.ModelAccounts, window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local heading = kit.page_header({
		title = "Accounts",
		compact = window.viewport.width < 520,
		actions = if window.state.phone_navigation then nil
			else { kit.button("Back to models", kit.dispatch({ kind = "back" }), "back-to-models", "ghost") },
	})
	local accounts = account_cards(window, nav, children, view.has_accounts)
	append_selectors(accounts, view.selectors)
	if #accounts == 0 then
		return ui.with_header(heading, ui.text("No accounts to sign in to here."))
	end
	return ui.with_header(heading, kit.stack(accounts, "normal"))
end

return table.freeze({ render = render, render_accounts = render_accounts })
