--!strict

local heiko = require("heiko")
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
			ui.style(
				ui.button(
					"Switch",
					dispatch({ kind = "google_switch", id = account.id }),
					"google-switch-" .. account.id
				),
				{ accessible_name = "Switch to " .. account.label }
			)
		)
	end
	return ui.style(ui.row(items), { spacing = "small" })
end

local function render(view_arg: heiko.GoogleAccount, window: heiko.Window, _nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local state: any = if window then (window :: any).state else nil
	local view: heiko.GoogleAccount = if state and state.google_account then state.google_account else view_arg
	local pieces: { heiko.Piece } = {}

	if view.placement == "setup" then
		table.insert(pieces, ui.style(ui.text(setup_heading(view.phase)), { text = "heading" }))
		table.insert(pieces, ui.text(view.summary))
	else
		table.insert(pieces, ui.style(ui.text("Google AI Ultra"), { text = "heading" }))
		table.insert(pieces, ui.style(ui.text(view.summary), { text = "caption" }))
	end

	local err = view.error
	if type(err) == "string" and #err > 0 then
		table.insert(pieces, ui.style(ui.text(err), { text = "caption", tone = "bad" }))
	end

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
	if #actions > 0 then
		table.insert(pieces, ui.style(ui.row(actions), { spacing = "normal" }))
	end

	if view.has_signin_slot then
		local slot = children["native/google-signin"]
		if slot then
			table.insert(pieces, slot)
		end
	end

	if #view.accounts > 0 then
		local rows: { heiko.Piece } = {}
		for _, account in view.accounts do
			table.insert(rows, account_row(account))
		end
		table.insert(pieces, ui.style(ui.stack(rows), { spacing = "small" }))
	end

	if view.placement == "models" and view.can_sign_out then
		table.insert(
			pieces,
			ui.button("Sign out", dispatch({ kind = "google_sign_out" }), "google-sign-out")
		)
	end

	return ui.style(ui.stack(pieces), { spacing = "normal" })
end

return table.freeze({ render = render })
