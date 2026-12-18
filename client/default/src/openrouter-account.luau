--!strict

local heiko = require("heiko")
local card = require("account-card")
local kit = require("ui-kit")
local ui = heiko.ui

local function account_row(account: heiko.OpenRouterAccountRow): heiko.Piece
	local can_switch = account.signed_in and not account.active
	return card.account_row({
		label = account.label,
		detail = account.detail,
		switch_action = if can_switch then kit.dispatch({ kind = "openrouter_switch", id = account.id }) else nil,
		switch_key = "openrouter-switch-" .. account.id,
	})
end

local function render(view: heiko.OpenRouterAccountView, _nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local pieces: { heiko.Piece } = {}

	card.add_head(pieces, view.placement, card.setup_heading(view.phase, "OpenRouter"), "OpenRouter", view.summary)

	card.add_error(pieces, view.error)

	local actions: { heiko.Piece } = {}
	if view.can_sign_in then
		local label = if view.phase == "failed"
			then "Try again"
			elseif view.placement == "models" and view.can_sign_out then "Add OpenRouter account"
			else "Sign in with OpenRouter"
		table.insert(
			actions,
			ui.button(label, kit.dispatch({ kind = "openrouter_sign_in" }), "openrouter-sign-in")
		)
	end
	if view.can_cancel then
		table.insert(
			actions,
			ui.button(
				"Cancel",
				kit.dispatch({ kind = "openrouter_cancel", attempt = view.attempt }),
				"openrouter-cancel"
			)
		)
	end
	card.add_actions(pieces, actions)

	card.add_signin_slot(pieces, view.has_signin_slot, children, "native/openrouter-signin")

	card.add_accounts(pieces, view.accounts, account_row)

	if view.placement == "models" and view.can_sign_out then
		table.insert(
			pieces,
			ui.button("Sign out", kit.dispatch({ kind = "openrouter_sign_out" }), "openrouter-sign-out")
		)
	end

	return ui.style(ui.stack(pieces), { spacing = "normal" })
end

return table.freeze({ render = render })
