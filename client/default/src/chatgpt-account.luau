--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function dispatch(payload: any): heiko.Action
	return payload :: any
end

local function setup_heading(phase: heiko.ChatGptSignInPhase): string
	if phase == "waiting" then
		return "Finish in your browser"
	elseif phase == "connected" then
		return "You're using your ChatGPT plan"
	elseif phase == "plan_disabled" then
		return "Allow heiko to use your plan"
	elseif phase == "not_eligible" then
		return "This account can't share its plan"
	end
	return "Connect heiko to ChatGPT"
end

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
	local items: { heiko.Piece } = {
		ui.style(ui.text(account.label), { text = "body" }),
		ui.style(ui.text(account_state_label(account.state)), { text = "caption" }),
	}
	if account.active then
		table.insert(items, ui.style(ui.text("Active"), { text = "caption" }))
	else
		table.insert(
			items,
			ui.style(
				ui.button(
					"Switch",
					dispatch({ kind = "chatgpt_switch", id = account.id }),
					"chatgpt-switch-" .. account.id
				),
				{ accessible_name = "Switch to " .. account.label }
			)
		)
	end
	return ui.style(ui.row(items), { spacing = "small" })
end

local function render(view_arg: heiko.ChatGptAccount, window: heiko.Window, _nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local state: any = if window then (window :: any).state else nil
	local view: heiko.ChatGptAccount = if state and state.chatgpt_account then state.chatgpt_account else view_arg
	local pieces: { heiko.Piece } = {}

	if view.placement == "setup" then
		table.insert(pieces, ui.style(ui.text(setup_heading(view.phase)), { text = "title" }))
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

	local err = view.error
	if type(err) == "string" and #err > 0 then
		table.insert(pieces, ui.style(ui.text(err), { text = "caption", tone = "bad" }))
	end

	local actions: { heiko.Piece } = {}
	if view.placement == "setup" then
		if view.can_continue then
			table.insert(
				actions,
				ui.style(ui.button("Continue", dispatch({ kind = "chatgpt_continue" }), "chatgpt-continue"), { variant = "primary" })
			)
		end
		if view.can_enable_plan_use then
			table.insert(
				actions,
				ui.style(
					ui.button(
						"Enable ChatGPT plan use",
						dispatch({ kind = "chatgpt_sign_in", consent = true }),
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
						dispatch({ kind = "chatgpt_sign_in", consent = false }),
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
						dispatch({ kind = "chatgpt_cancel", attempt = view.attempt }),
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
					dispatch({ kind = "chatgpt_sign_in", consent = false }),
					"chatgpt-sign-in"
				)
			)
		end
		if view.can_cancel then
			table.insert(
				actions,
				ui.button(
					"Cancel",
					dispatch({ kind = "chatgpt_cancel", attempt = view.attempt }),
					"chatgpt-cancel"
				)
			)
		end
	end
	if #actions > 0 then
		table.insert(pieces, ui.style(ui.row(actions), { spacing = "normal" }))
	end

	if view.has_signin_slot then
		local slot = children["native/chatgpt-signin"]
		if slot then
			table.insert(pieces, slot)
		end
	end

	if view.placement == "models" and #view.accounts > 0 then
		local rows: { heiko.Piece } = {}
		for _, account in view.accounts do
			table.insert(rows, account_row(account))
		end
		table.insert(pieces, ui.style(ui.stack(rows), { spacing = "small" }))
	end

	if view.placement == "models" then
		local footer: { heiko.Piece } = {}
		if view.can_enable_plan_use then
			table.insert(
				footer,
				ui.button(
					"Enable ChatGPT plan use",
					dispatch({ kind = "chatgpt_sign_in", consent = true }),
					"chatgpt-enable-plan-use"
				)
			)
		end
		if view.can_reauth then
			table.insert(
				footer,
				ui.button(
					"Sign in again",
					dispatch({ kind = "chatgpt_sign_in", consent = false }),
					"chatgpt-reauth"
				)
			)
		end
		if view.can_sign_out then
			table.insert(
				footer,
				ui.button("Sign out", dispatch({ kind = "chatgpt_sign_out" }), "chatgpt-sign-out")
			)
		end
		if #footer > 0 then
			table.insert(pieces, ui.style(ui.row(footer), { spacing = "normal" }))
		end
	end

	return ui.style(ui.stack(pieces), { spacing = "normal" })
end

return table.freeze({ render = render })
