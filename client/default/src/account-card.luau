--!strict

--- What the provider account cards share (ChatGPT, Google, OpenRouter):
--- the pieces each card adds in the same way. What a card says, and the
--- actions it sends, stay in the card.

local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui

export type Account = { id: string, label: string, active: boolean }
export type SignedAccount = Account & { signed_in: boolean }
export type View<Row> = {
	placement: "setup" | "models",
	attempt: number,
	phase: "unconfigured" | "idle" | "waiting" | "connected" | "plan_disabled" | "not_eligible" | "failed",
	summary: string,
	error: string?,
	accounts: { Row },
	can_sign_in: boolean,
	can_cancel: boolean,
	can_sign_out: boolean,
	has_signin_slot: boolean,
}

export type AccountRowOptions = {
	label: string,
	detail: string?,
	active_caption: boolean?,
	switch_action: heiko.Action?,
	switch_key: string?,
}

--- The button that makes the account `label` the active one.
local function switch_button(label: string, action: heiko.Action, key: string): heiko.Piece
	return ui.style(ui.button("Switch", action, key), { variant = "ghost", accessible_name = "Switch to " .. label })
end

--- Heading for a provider's sign-in phase in setup. Uses `overrides[phase]`
--- when given; otherwise falls back to the standard browser sign-in copy
--- for `provider` (or `overrides.default` when set).
local function setup_heading(phase: string, provider: string, overrides: { [string]: string }?): string
	if overrides ~= nil then
		local custom = overrides[phase]
		if custom ~= nil then
			return custom
		end
	end
	if phase == "waiting" then
		return "Finish signing in in your browser"
	elseif phase == "connected" then
		return provider .. " connected"
	end
	local fallback = overrides and overrides["default"]
	if fallback then
		return fallback
	end
	return if phase == "failed" then provider .. " sign-in did not finish" else "Connect " .. provider
end

--- One row in an account list: label, optional caption detail, and either
--- an "Active" caption or a Switch button.
local function account_row(opts: AccountRowOptions): heiko.Piece
	local about: { heiko.Piece } = { kit.body(opts.label) }
	local detail = kit.non_empty(opts.detail)
	if detail ~= nil then
		table.insert(about, kit.caption(detail))
	end
	local items: { heiko.Piece } = { ui.style(ui.stack(about), { spacing = "none", grow = true }) }
	if opts.active_caption then
		table.insert(items, kit.caption("Active"))
	elseif opts.switch_action ~= nil and opts.switch_key ~= nil then
		table.insert(items, switch_button(opts.label, opts.switch_action, opts.switch_key))
	end
	return kit.row(items, "small", "center")
end

--- Adds a card's head: in setup the heading of its phase over the
--- summary, else the provider's `name` over the summary as a caption.
local function add_head(pieces: { heiko.Piece }, placement: string, setup_heading: string, name: string, summary: string)
	if placement == "setup" then
		table.insert(pieces, kit.heading(setup_heading))
		table.insert(pieces, ui.text(summary))
	else
		table.insert(pieces, kit.heading(name))
		table.insert(pieces, kit.caption(summary))
	end
end

--- Adds why the last attempt failed, when the view says.
local function add_error(pieces: { heiko.Piece }, err: string?)
	local banner = kit.error_banner(err)
	if banner ~= nil then
		table.insert(pieces, banner)
	end
end

--- Adds the host's sign-in piece, the child `name`, when the view has
--- one and the host gave it.
local function add_signin_slot(pieces: { heiko.Piece }, has_slot: boolean, children: heiko.RootChildren, name: string)
	if has_slot then
		local slot = children[name]
		if slot then
			table.insert(pieces, slot)
		end
	end
end

--- Adds a `row` for each of `accounts`, when there are any.
local function add_accounts<T>(pieces: { heiko.Piece }, accounts: { T }, row: (T) -> heiko.Piece)
	if #accounts > 0 then
		local rows: { heiko.Piece } = {}
		for _, account in accounts do
			table.insert(rows, row(account))
		end
		table.insert(pieces, kit.stack(rows, "small"))
	end
end

type ProviderCardSpec<Row> = {
	name: string,
	setup_headings: { [string]: string }?,
	head: { heiko.Piece }?,
	actions: { heiko.Piece },
	signin_slot: string,
	children: heiko.RootChildren,
	account_row: ((Row) -> heiko.Piece)?,
	footer: { heiko.Piece }?,
}

--- Renders a complete provider account card (head, error, actions, native
--- sign-in slot, saved accounts list, and optional footer actions).
local function render_provider<Row>(window: heiko.Window, view: View<Row>, spec: ProviderCardSpec<Row>): heiko.Piece
	local compact = window.viewport.width < 720
	local pieces: { heiko.Piece } = {}
	if spec.head ~= nil then
		for _, piece in spec.head do
			table.insert(pieces, piece)
		end
	else
		add_head(
			pieces,
			view.placement,
			setup_heading(view.phase, spec.name, spec.setup_headings),
			spec.name,
			view.summary
		)
	end
	add_error(pieces, view.error)
	if #spec.actions > 0 then
		table.insert(pieces, kit.actions(spec.actions, compact))
	end
	add_signin_slot(pieces, view.has_signin_slot, spec.children, spec.signin_slot)
	if spec.account_row then
		add_accounts(pieces, view.accounts, spec.account_row)
	end
	if spec.footer ~= nil and #spec.footer > 0 then
		table.insert(pieces, kit.actions(spec.footer, compact))
	end
	return kit.stack(pieces, "normal")
end

return table.freeze({
	switch_button = switch_button,
	setup_heading = setup_heading,
	account_row = account_row,
	render_provider = render_provider,
})
