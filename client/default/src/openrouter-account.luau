--!strict

local heiko = require("@heiko")
local card = require("./account-card")
local kit = require("./ui-kit")
local ui = heiko.ui

type Account = card.SignedAccount & { detail: string }

local function account_row(account: Account): heiko.Piece
	local can_switch = account.signed_in and not account.active
	return card.account_row({
		label = account.label,
		detail = account.detail,
		switch_action = if can_switch then kit.dispatch({ kind = "openrouter_switch", id = account.id }) else nil,
		switch_key = "openrouter-switch-" .. account.id,
	})
end

local function render(view: card.View<Account>, window: heiko.Window, _nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local actions: { heiko.Piece } = {}
	if view.can_sign_in then
		local label = if view.phase == "failed"
			then "Try again"
			elseif view.placement == "models" and view.can_sign_out then "Add OpenRouter account"
			else "Sign in with OpenRouter"
		table.insert(actions, ui.button(label, kit.dispatch({ kind = "openrouter_sign_in" }), "openrouter-sign-in"))
	end
	if view.can_cancel then
		table.insert(actions, ui.button("Cancel", kit.dispatch({ kind = "openrouter_cancel", attempt = view.attempt }), "openrouter-cancel"))
	end
	local footer: { heiko.Piece } = {}
	if view.placement == "models" and view.can_sign_out then
		table.insert(footer, ui.button("Sign out", kit.dispatch({ kind = "openrouter_sign_out" }), "openrouter-sign-out"))
	end
	return card.render_provider(window, view, {
		name = "OpenRouter",
		actions = actions,
		signin_slot = "native/openrouter-signin",
		children = children,
		account_row = account_row,
		footer = footer,
	})
end

return table.freeze({ render = render })
