--!strict

local heiko = require("heiko")
local card = require("account-card")
local kit = require("ui-kit")
local ui = heiko.ui

local SETUP_HEADINGS: { [string]: string } = {
	waiting = "Finish in your browser",
	connected = "You're using your ChatGPT plan",
	plan_disabled = "Allow heiko to use your plan",
	not_eligible = "This account can't share its plan",
	default = "Connect heiko to ChatGPT",
}

local function account_state_label(state: heiko.ChatGptAccountState): string
	if state == "plan" then
		return "Plan use enabled"
	elseif state == "plan_disabled" then
		return "Plan use not enabled"
	end
	return "Signed out"
end

local function models_status_label(view: heiko.ChatGptAccount): string
	if view.phase == "waiting" then
		return "Waiting"
	elseif view.phase == "connected" then
		return "Connected"
	elseif view.phase == "plan_disabled" then
		return "Plan use off"
	elseif view.phase == "not_eligible" then
		return "Not eligible"
	elseif view.can_reauth then
		return "Signed out"
	end
	return "Not signed in"
end

local function account_row(account: heiko.ChatGptAccountRow): heiko.Piece
	return card.account_row({
		label = account.label,
		detail = account_state_label(account.state),
		active_caption = account.active,
		switch_action = if not account.active then kit.dispatch({ kind = "chatgpt_switch", id = account.id }) else nil,
		switch_key = "chatgpt-switch-" .. account.id,
	})
end

local function render(view_arg: heiko.ChatGptAccount, window: heiko.Window, _nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local state: any = if window then (window :: any).state else nil
	local view: heiko.ChatGptAccount = if state and state.chatgpt_account then state.chatgpt_account else view_arg
	local pieces: { heiko.Piece } = {}

	if view.placement == "setup" then
		table.insert(pieces, ui.style(ui.text(card.setup_heading(view.phase, "ChatGPT", SETUP_HEADINGS)), { text = "title" }))
		table.insert(pieces, ui.text(view.summary))

		local active = view.active_account
		if type(active) == "string" and #active > 0 then
			if view.phase == "connected" then
				table.insert(pieces, ui.style(ui.text("Plan use allowed · " .. active), { text = "caption" }))
			elseif view.phase == "plan_disabled" then
				table.insert(pieces, ui.style(ui.text("Plan use off · " .. active), { text = "caption" }))
			elseif view.phase == "not_eligible" then
				table.insert(pieces, ui.style(ui.text("Not eligible · " .. active), { text = "caption" }))
			end
		end

		if view.phase == "idle" or view.phase == "failed" then
			table.insert(pieces, ui.style(ui.text("Needs ChatGPT Plus or Pro."), { text = "caption" }))
			table.insert(
				pieces,
				ui.style(
					ui.stack({
						ui.text("1. Sign in to ChatGPT"),
						ui.text("2. Pick a workspace"),
						ui.text("3. Keep the name “heiko”"),
						ui.text("4. Allow plan use"),
					}),
					{ spacing = "small" }
				)
			)
		elseif view.phase == "not_eligible" then
			table.insert(
				pieces,
				ui.style(
					ui.stack({
						ui.text("The plan isn't Plus or Pro"),
						ui.text("A workspace admin turned app access off"),
						ui.text("Plan use isn't offered in your region yet"),
					}),
					{ spacing = "small" }
				)
			)
			local detail = view.ineligible_detail
			if type(detail) == "string" and #detail > 0 then
				table.insert(pieces, ui.style(ui.text(detail), { text = "caption" }))
			end
		end
	else
		table.insert(
			pieces,
			ui.style(
				ui.row({
					ui.style(ui.text("ChatGPT"), { text = "heading" }),
					ui.style(ui.text(models_status_label(view)), { text = "caption" }),
				}),
				{ spacing = "small" }
			)
		)
		table.insert(pieces, ui.style(ui.text(view.summary), { text = "caption" }))
	end

	card.add_error(pieces, view.error)

	local actions: { heiko.Piece } = {}
	if view.placement == "setup" then
		if view.can_continue then
			table.insert(
				actions,
				ui.style(ui.button("Continue", kit.dispatch({ kind = "chatgpt_continue" }), "chatgpt-continue"), { variant = "primary" })
			)
		end
		if view.can_enable_plan_use then
			table.insert(
				actions,
				ui.style(
					ui.button(
						"Enable ChatGPT plan use",
						kit.dispatch({ kind = "chatgpt_sign_in", consent = true }),
						"chatgpt-enable-plan-use"
					),
					{ variant = "primary" }
				)
			)
		end
		if view.can_sign_in then
			local label = if view.phase == "plan_disabled"
				then "Use another account"
				elseif view.phase == "not_eligible" then "Use another ChatGPT account"
				else "Continue with ChatGPT →"
			table.insert(
				actions,
				ui.style(
					ui.button(
						label,
						kit.dispatch({ kind = "chatgpt_sign_in", consent = false }),
						"chatgpt-sign-in"
					),
					{ variant = "primary" }
				)
			)
		end
		if view.can_cancel then
			table.insert(
				actions,
				ui.style(
					ui.button(
						"Cancel",
						kit.dispatch({ kind = "chatgpt_cancel", attempt = view.attempt }),
						"chatgpt-cancel"
					),
					{ variant = "ghost" }
				)
			)
		end
	else
		if view.can_sign_in then
			local label = if #view.accounts == 0 then "Continue with ChatGPT" else "Add account"
			table.insert(
				actions,
				ui.button(
					label,
					kit.dispatch({ kind = "chatgpt_sign_in", consent = false }),
					"chatgpt-sign-in"
				)
			)
		end
		if view.can_cancel then
			table.insert(
				actions,
				ui.button(
					"Cancel",
					kit.dispatch({ kind = "chatgpt_cancel", attempt = view.attempt }),
					"chatgpt-cancel"
				)
			)
		end
	end
	card.add_actions(pieces, actions)

	card.add_signin_slot(pieces, view.has_signin_slot, children, "native/chatgpt-signin")

	if view.placement == "models" then
		card.add_accounts(pieces, view.accounts, account_row)
	end

	if view.placement == "models" then
		local footer: { heiko.Piece } = {}
		if view.can_enable_plan_use then
			table.insert(
				footer,
				ui.button(
					"Enable ChatGPT plan use",
					kit.dispatch({ kind = "chatgpt_sign_in", consent = true }),
					"chatgpt-enable-plan-use"
				)
			)
		end
		if view.can_reauth then
			table.insert(
				footer,
				ui.button(
					"Sign in again",
					kit.dispatch({ kind = "chatgpt_sign_in", consent = false }),
					"chatgpt-reauth"
				)
			)
		end
		if view.can_sign_out then
			table.insert(
				footer,
				ui.button("Sign out", kit.dispatch({ kind = "chatgpt_sign_out" }), "chatgpt-sign-out")
			)
		end
		card.add_actions(pieces, footer)
	end

	return ui.style(ui.stack(pieces), { spacing = "normal" })
end

return table.freeze({ render = render })
