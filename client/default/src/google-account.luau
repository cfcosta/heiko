--!strict

local heiko = require("heiko")
local card = require("account-card")
local ui = heiko.ui

local function dispatch(payload: any): heiko.Action
	return payload :: any
end

local function setup_heading(phase: heiko.GoogleSignInPhase): string
	if phase == "waiting" then
		return "Finish signing in in your browser"
	elseif phase == "connected" then
		return "Google AI Ultra connected"
	elseif phase == "failed" then
		return "Google sign-in did not finish"
	end
	return "Connect Google AI Ultra"
end

local function account_status(account: heiko.GoogleAccountRow): string
	if account.active and account.signed_in then
		return "Active"
	elseif account.signed_in then
		return "Signed in"
	end
	return "Signed out"
end

local function account_row(account: heiko.GoogleAccountRow): heiko.Piece
	local items: { heiko.Piece } = {
		ui.style(ui.text(account.label), { text = "body" }),
		ui.style(ui.text(account_status(account)), { text = "caption" }),
	}
	if account.signed_in and not account.active then
		table.insert(
			items,
			card.switch_button(
				account.label,
				dispatch({ kind = "google_switch", id = account.id }),
				"google-switch-" .. account.id
			)
		)
	end
	return ui.style(ui.row(items), { spacing = "small" })
end

local function render(view_arg: heiko.GoogleAccount, window: heiko.Window, _nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local state: any = if window then (window :: any).state else nil
	local view: heiko.GoogleAccount = if state and state.google_account then state.google_account else view_arg
	local pieces: { heiko.Piece } = {}

	card.add_head(pieces, view.placement, setup_heading(view.phase), "Google AI Ultra", view.summary)

	card.add_error(pieces, view.error)

	local actions: { heiko.Piece } = {}
	if view.can_sign_in then
		local label = if view.placement == "models" and view.can_sign_out
			then "Add Google account"
			else "Sign in with Google"
		table.insert(
			actions,
			ui.button(
				label,
				dispatch({ kind = "google_sign_in", force_consent = false }),
				"google-sign-in"
			)
		)
	end
	if view.can_retry_force_consent then
		table.insert(
			actions,
			ui.button(
				"Try again",
				dispatch({ kind = "google_sign_in", force_consent = true }),
				"google-retry-consent"
			)
		)
	end
	if view.can_cancel then
		table.insert(
			actions,
			ui.button(
				"Cancel",
				dispatch({ kind = "google_cancel", attempt = view.attempt }),
				"google-cancel"
			)
		)
	end
	card.add_actions(pieces, actions)

	card.add_signin_slot(pieces, view.has_signin_slot, children, "native/google-signin")

	card.add_accounts(pieces, view.accounts, account_row)

	if view.placement == "models" and view.can_sign_out then
		table.insert(
			pieces,
			ui.button("Sign out", dispatch({ kind = "google_sign_out" }), "google-sign-out")
		)
	end

	return ui.style(ui.stack(pieces), { spacing = "normal" })
end

return table.freeze({ render = render })
