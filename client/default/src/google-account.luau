--!strict

local heiko = require("@heiko")
local card = require("./account-card")
local kit = require("./ui-kit")
local ui = heiko.ui

local SETUP_HEADINGS: { [string]: string } = {
	failed = "Google sign-in did not finish",
}

local function account_status(account: heiko.GoogleAccountRow): string
	if account.active and account.signed_in then
		return "Active"
	elseif account.signed_in then
		return "Signed in"
	end
	return "Signed out"
end

local function account_row(account: heiko.GoogleAccountRow): heiko.Piece
	local can_switch = account.signed_in and not account.active
	return card.account_row({
		label = account.label,
		detail = account_status(account),
		switch_action = if can_switch then kit.dispatch({ kind = "google_switch", id = account.id }) else nil,
		switch_key = "google-switch-" .. account.id,
	})
end

local function render(view_arg: heiko.GoogleAccount, window: heiko.Window, _nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local state: any = if window then (window :: any).state else nil
	local view: heiko.GoogleAccount = if state and state.google_account then state.google_account else view_arg
	local actions: { heiko.Piece } = {}
	if view.can_sign_in then
		local label = if view.placement == "models" and view.can_sign_out
			then "Add Google account"
			else "Sign in with Google"
		table.insert(actions, ui.button(label, kit.dispatch({ kind = "google_sign_in", force_consent = false }), "google-sign-in"))
	end
	if view.can_retry_force_consent then
		table.insert(actions, ui.button("Try again", kit.dispatch({ kind = "google_sign_in", force_consent = true }), "google-retry-consent"))
	end
	if view.can_cancel then
		table.insert(actions, ui.button("Cancel", kit.dispatch({ kind = "google_cancel", attempt = view.attempt }), "google-cancel"))
	end
	local footer: { heiko.Piece } = {}
	if view.placement == "models" and view.can_sign_out then
		table.insert(footer, ui.button("Sign out", kit.dispatch({ kind = "google_sign_out" }), "google-sign-out"))
	end
	return card.render_provider({
		name = "Google AI Ultra",
		placement = view.placement,
		phase = view.phase,
		summary = view.summary,
		setup_headings = SETUP_HEADINGS,
		error = view.error,
		actions = actions,
		has_signin_slot = view.has_signin_slot,
		signin_slot = "native/google-signin",
		children = children,
		accounts = view.accounts,
		account_row = account_row,
		footer = footer,
	})
end

return table.freeze({ render = render })
