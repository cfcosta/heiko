--!strict

--- What the provider account cards share (ChatGPT, Google, OpenRouter):
--- the pieces each card adds in the same way. What a card says, and the
--- actions it sends, stay in the card.

local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui

export type AccountRowOptions = {
	label: string,
	detail: string?,
	active_caption: boolean?,
	switch_action: heiko.Action?,
	switch_key: string?,
}

--- The button that makes the account `label` the active one.
local function switch_button(label: string, action: heiko.Action, key: string): heiko.Piece
	return ui.style(ui.button("Switch", action, key), { accessible_name = "Switch to " .. label })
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
	elseif phase == "failed" then
		if overrides ~= nil and overrides.default ~= nil then
			return overrides.default
		end
		return provider .. " sign-in did not finish"
	end
	if overrides ~= nil and overrides.default ~= nil then
		return overrides.default
	end
	return "Connect " .. provider
end

--- One row in an account list: label, optional caption detail, and either
--- an "Active" caption or a Switch button.
local function account_row(opts: AccountRowOptions): heiko.Piece
	local items: { heiko.Piece } = {
		kit.body(opts.label),
	}
	local detail = kit.non_empty(opts.detail)
	if detail ~= nil then
		table.insert(items, kit.caption(detail))
	end
	if opts.active_caption then
		table.insert(items, kit.caption("Active"))
	elseif opts.switch_action ~= nil and opts.switch_key ~= nil then
		table.insert(items, switch_button(opts.label, opts.switch_action, opts.switch_key))
	end
	return kit.row(items, "small")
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
local function add_error(pieces: { heiko.Piece }, err: any)
	local banner = kit.error_banner(err)
	if banner ~= nil then
		table.insert(pieces, banner)
	end
end

--- Adds `actions` as a row, when there are any.
local function add_actions(pieces: { heiko.Piece }, actions: { heiko.Piece })
	if #actions > 0 then
		table.insert(pieces, kit.row(actions, "normal"))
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

export type ProviderCardSpec = {
	name: string,
	placement: string,
	phase: string,
	summary: string,
	setup_headings: { [string]: string }?,
	head: { heiko.Piece }?,
	error: any?,
	actions: { heiko.Piece },
	has_signin_slot: boolean,
	signin_slot: string,
	children: heiko.RootChildren,
	accounts: { any }?,
	account_row: ((any) -> heiko.Piece)?,
	footer: { heiko.Piece }?,
}

--- Renders a complete provider account card (head, error, actions, native
--- sign-in slot, saved accounts list, and optional footer actions).
local function render_provider(spec: ProviderCardSpec): heiko.Piece
	local pieces: { heiko.Piece } = {}
	if spec.head ~= nil then
		for _, piece in spec.head do
			table.insert(pieces, piece)
		end
	else
		add_head(
			pieces,
			spec.placement,
			setup_heading(spec.phase, spec.name, spec.setup_headings),
			spec.name,
			spec.summary
		)
	end
	add_error(pieces, spec.error)
	add_actions(pieces, spec.actions)
	add_signin_slot(pieces, spec.has_signin_slot, spec.children, spec.signin_slot)
	if spec.accounts ~= nil and spec.account_row ~= nil then
		add_accounts(pieces, spec.accounts, spec.account_row)
	end
	if spec.footer ~= nil then
		for _, piece in spec.footer do
			table.insert(pieces, piece)
		end
	end
	return kit.stack(pieces, "normal")
end

return table.freeze({
	switch_button = switch_button,
	setup_heading = setup_heading,
	account_row = account_row,
	add_head = add_head,
	add_error = add_error,
	add_actions = add_actions,
	add_signin_slot = add_signin_slot,
	add_accounts = add_accounts,
	render_provider = render_provider,
})
