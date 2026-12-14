--!strict

local heiko = require("heiko")
local ui = heiko.ui
local openrouter_account = require("openrouter-account")
local google_account = require("google-account")
local chatgpt_account = require("chatgpt-account")
local decide_settings = require("decide-settings")
local KEY = "models-page"

local function account_card(piece: heiko.Piece): heiko.Piece
	return ui.style(ui.stack({piece}), {surface = "card"})
end

local function model_row(model: heiko.ModelsPageRow, nav: heiko.Navigation): heiko.Piece
	local name = model.label
	-- The name can be shared by distinct models. Identify the choice where it is activated.
	if model.model ~= model.label then
		name ..= " · " .. model.model
	end
	local choose = ui.style(ui.button(name, nav.models_page({kind = "select", row = model.id}), "select"), {selected = model.active})
	local detail = model.provider
	if model.context ~= "" then
		detail = if detail == "" then model.context .. " context" else detail .. " · " .. model.context .. " context"
	end
	if model.active then
		detail = if detail == "" then "Active model" else detail .. " · Active model"
	end
	return ui.style(ui.stack({choose, ui.style(ui.text(detail), {text = "caption"})}), {spacing = "none"})
end

local function render(models: heiko.ModelsPage, window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local header = ui.style(ui.row({
		ui.style(ui.text("Models and accounts"), {text = "heading"}),
		ui.style(ui.button("Refresh models", nav.models_page({kind = "refresh"}), "refresh"), {variant = "secondary"}),
	}), {justify = "between", spacing = "normal"})
	local source: heiko.VirtualSource = {
		key = KEY,
		count = models.count,
		revision = models.revision,
		row_height = 60,
		locate = function(_) return models.anchor_index end,
		read_rows = function(start, length)
			local rows: {heiko.VirtualRow} = {}
			for index = start, start + length - 1 do
				local model = models.rows[index - models.start + 1]
				table.insert(rows, {id = model.id, content = model_row(model, nav)})
			end
			return {revision = models.revision, rows = rows}
		end,
	}
	local body = if models.count == 0 then ui.text("No models are available.") else ui.virtual_list(source, window.virtual_lists[KEY])
	local account_pieces: {heiko.Piece} = {}
	if window.chatgpt_account and window.chatgpt_account.placement == "models" then
		table.insert(account_pieces, account_card(chatgpt_account.render(window.chatgpt_account, window, nav, children)))
	end
	if window.openrouter_account and window.openrouter_account.placement == "models" then
		table.insert(account_pieces, account_card(openrouter_account.render(window.openrouter_account, nav, children)))
	end
	if window.google_account and window.google_account.placement == "models" then
		table.insert(account_pieces, account_card(google_account.render(window.google_account, window, nav, children)))
	end
	if window.decide_settings and window.decide_settings.placement == "models" then
		table.insert(account_pieces, account_card(decide_settings.render_card(window.decide_settings, nav, children)))
	end
	if models.has_accounts then
		local native_accounts = children["native/model-accounts"]
		if native_accounts then
			table.insert(account_pieces, account_card(native_accounts))
		end
	end
	local accounts: heiko.Piece? = nil
	if #account_pieces == 1 then
		accounts = account_pieces[1]
	elseif #account_pieces > 1 then
		accounts = ui.style(ui.stack(account_pieces), {spacing = "normal"})
	end
	if accounts then
		body = if window.viewport.width >= 1100 then ui.split(accounts, body, 360) else ui.with_header(accounts, body)
	end
	local error_text = models.error
	local heading = if error_text then ui.stack({header, ui.style(ui.text(error_text), {text = "caption", tone = "bad"})}) else header
	return ui.with_header(heading, body)
end

return table.freeze({render = render})
