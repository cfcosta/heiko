--!strict

local heiko = require("heiko")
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
			ui.style(
				ui.button(
					"Switch",
					dispatch({ kind = "openrouter_switch", id = account.id }),
					"openrouter-switch-" .. account.id
				),
				{ accessible_name = "Switch to " .. account.label }
			)
		)
	end
	return ui.style(ui.row(items), { spacing = "small" })
end

local function render(view: heiko.OpenRouterAccountView, _nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local pieces: { heiko.Piece } = {}

	if view.placement == "setup" then
		table.insert(pieces, ui.style(ui.text(setup_heading(view.phase)), { text = "heading" }))
		table.insert(pieces, ui.text(view.summary))
	else
		table.insert(pieces, ui.style(ui.text("OpenRouter"), { text = "heading" }))
		table.insert(pieces, ui.style(ui.text(view.summary), { text = "caption" }))
	end

	local err = view.error
	if type(err) == "string" and #err > 0 then
		table.insert(pieces, ui.style(ui.text(err), { text = "caption", tone = "bad" }))
	end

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
	if #actions > 0 then
		table.insert(pieces, ui.style(ui.row(actions), { spacing = "normal" }))
	end

	if view.has_signin_slot then
		local slot = children["native/openrouter-signin"]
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
			ui.button("Sign out", dispatch({ kind = "openrouter_sign_out" }), "openrouter-sign-out")
		)
	end

	return ui.style(ui.stack(pieces), { spacing = "normal" })
end

return table.freeze({ render = render })
