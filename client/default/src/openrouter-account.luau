--!strict

local heiko = require("heiko")
local card = require("account-card")
local ui = heiko.ui

local function dispatch(payload: any): heiko.Action
	return payload :: any
end

local function setup_heading(phase: heiko.OpenRouterSignInPhase): string
	if phase == "waiting" then
		return "Finish signing in in your browser"
	elseif phase == "connected" then
		return "OpenRouter connected"
	elseif phase == "failed" then
		return "OpenRouter sign-in did not finish"
	end
	return "Connect OpenRouter"
end

local function account_row(account: heiko.OpenRouterAccountRow): heiko.Piece
	local items: { heiko.Piece } = {
		ui.style(ui.text(account.label), { text = "body" }),
	}
	local detail = account.detail
	if type(detail) == "string" and #detail > 0 then
		table.insert(items, ui.style(ui.text(detail), { text = "caption" }))
	end
	if account.signed_in and not account.active then
		table.insert(
			items,
			card.switch_button(
				account.label,
				dispatch({ kind = "openrouter_switch", id = account.id }),
				"openrouter-switch-" .. account.id
			)
		)
	end
	return ui.style(ui.row(items), { spacing = "small" })
end

local function render(view: heiko.OpenRouterAccountView, _nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local pieces: { heiko.Piece } = {}

	card.add_head(pieces, view.placement, setup_heading(view.phase), "OpenRouter", view.summary)

	card.add_error(pieces, view.error)

	local actions: { heiko.Piece } = {}
	if view.can_sign_in then
		local label = if view.phase == "failed"
			then "Try again"
			elseif view.placement == "models" and view.can_sign_out then "Add OpenRouter account"
			else "Sign in with OpenRouter"
		table.insert(
			actions,
			ui.button(label, dispatch({ kind = "openrouter_sign_in" }), "openrouter-sign-in")
		)
	end
	if view.can_cancel then
		table.insert(
			actions,
			ui.button(
				"Cancel",
				dispatch({ kind = "openrouter_cancel", attempt = view.attempt }),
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
			ui.button("Sign out", dispatch({ kind = "openrouter_sign_out" }), "openrouter-sign-out")
		)
	end

	return ui.style(ui.stack(pieces), { spacing = "normal" })
end

return table.freeze({ render = render })
