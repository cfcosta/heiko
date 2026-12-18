--!strict

local heiko = require("@heiko")
local card = require("./account-card")
local kit = require("./ui-kit")
local ui = heiko.ui

local SETUP_HEADINGS: { [string]: string } = {
	waiting = "Finish in your browser",
	connected = "You're using your ChatGPT plan",
	plan_disabled = "Allow heiko to use your plan",
	not_eligible = "This account can't share its plan",
	default = "Connect heiko to ChatGPT",
}

local ACTIVE_PREFIXES: { [string]: string } = {
	connected = "Plan use allowed · ",
	plan_disabled = "Plan use off · ",
	not_eligible = "Not eligible · ",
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

local function build_head(view: heiko.ChatGptAccount): { heiko.Piece }
	local head: { heiko.Piece } = {}
	if view.placement == "setup" then
		table.insert(head, kit.title(card.setup_heading(view.phase, "ChatGPT", SETUP_HEADINGS)))
		table.insert(head, ui.text(view.summary))
		local active = kit.non_empty(view.active_account)
		local prefix = ACTIVE_PREFIXES[view.phase]
		if active ~= nil and prefix ~= nil then
			table.insert(head, kit.caption(prefix .. active))
		end
		if view.phase == "idle" or view.phase == "failed" then
			table.insert(head, kit.caption("Needs ChatGPT Plus or Pro."))
			table.insert(head, kit.stack({
				ui.text("1. Sign in to ChatGPT"),
				ui.text("2. Pick a workspace"),
				ui.text("3. Keep the name “heiko”"),
				ui.text("4. Allow plan use"),
			}, "small"))
		elseif view.phase == "not_eligible" then
			table.insert(head, kit.stack({
				ui.text("The plan isn't Plus or Pro"),
				ui.text("A workspace admin turned app access off"),
				ui.text("Plan use isn't offered in your region yet"),
			}, "small"))
			local detail = kit.non_empty(view.ineligible_detail)
			if detail ~= nil then
				table.insert(head, kit.caption(detail))
			end
		end
	else
		table.insert(head, kit.row({ kit.heading("ChatGPT"), kit.caption(models_status_label(view)) }, "small"))
		table.insert(head, kit.caption(view.summary))
	end
	return head
end

local function render(view_arg: heiko.ChatGptAccount, window: heiko.Window, _nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local state: any = if window then (window :: any).state else nil
	local view: heiko.ChatGptAccount = if state and state.chatgpt_account then state.chatgpt_account else view_arg
	local actions: { heiko.Piece } = {}
	local footer: { heiko.Piece } = {}

	if view.placement == "setup" then
		if view.can_continue then
			table.insert(actions, kit.button("Continue", kit.dispatch({ kind = "chatgpt_continue" }), "primary", "chatgpt-continue"))
		end
		if view.can_enable_plan_use then
			table.insert(actions, kit.button("Enable ChatGPT plan use", kit.dispatch({ kind = "chatgpt_sign_in", consent = true }), "primary", "chatgpt-enable-plan-use"))
		end
		if view.can_sign_in then
			local label = if view.phase == "plan_disabled"
				then "Use another account"
				elseif view.phase == "not_eligible" then "Use another ChatGPT account"
				else "Continue with ChatGPT →"
			table.insert(actions, kit.button(label, kit.dispatch({ kind = "chatgpt_sign_in", consent = false }), "primary", "chatgpt-sign-in"))
		end
		if view.can_cancel then
			table.insert(actions, kit.button("Cancel", kit.dispatch({ kind = "chatgpt_cancel", attempt = view.attempt }), "ghost", "chatgpt-cancel"))
		end
	else
		if view.can_sign_in then
			local label = if #view.accounts == 0 then "Continue with ChatGPT" else "Add account"
			table.insert(actions, ui.button(label, kit.dispatch({ kind = "chatgpt_sign_in", consent = false }), "chatgpt-sign-in"))
		end
		if view.can_cancel then
			table.insert(actions, ui.button("Cancel", kit.dispatch({ kind = "chatgpt_cancel", attempt = view.attempt }), "chatgpt-cancel"))
		end
		local footer_actions: { heiko.Piece } = {}
		if view.can_enable_plan_use then
			table.insert(footer_actions, ui.button("Enable ChatGPT plan use", kit.dispatch({ kind = "chatgpt_sign_in", consent = true }), "chatgpt-enable-plan-use"))
		end
		if view.can_reauth then
			table.insert(footer_actions, ui.button("Sign in again", kit.dispatch({ kind = "chatgpt_sign_in", consent = false }), "chatgpt-reauth"))
		end
		if view.can_sign_out then
			table.insert(footer_actions, ui.button("Sign out", kit.dispatch({ kind = "chatgpt_sign_out" }), "chatgpt-sign-out"))
		end
		card.add_actions(footer, footer_actions)
	end

	return card.render_provider({
		name = "ChatGPT",
		placement = view.placement,
		phase = view.phase,
		summary = view.summary,
		head = build_head(view),
		error = view.error,
		actions = actions,
		has_signin_slot = view.has_signin_slot,
		signin_slot = "native/chatgpt-signin",
		children = children,
		accounts = if view.placement == "models" then view.accounts else nil,
		account_row = account_row,
		footer = footer,
	})
end

return table.freeze({ render = render })
