--!strict

--- What the provider account cards share (ChatGPT, Google, OpenRouter):
--- the pieces each card adds in the same way. What a card says, and the
--- actions it sends, stay in the card.

local heiko = require("heiko")
local kit = require("ui-kit")
local ui = heiko.ui

--- The button that makes the account `label` the active one.
local function switch_button(label: string, action: heiko.Action, key: string): heiko.Piece
	return ui.style(ui.button("Switch", action, key), { accessible_name = "Switch to " .. label })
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
		table.insert(pieces, ui.style(ui.row(actions), { spacing = "normal" }))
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
		table.insert(pieces, ui.style(ui.stack(rows), { spacing = "small" }))
	end
end

return table.freeze({
	switch_button = switch_button,
	add_head = add_head,
	add_error = add_error,
	add_actions = add_actions,
	add_signin_slot = add_signin_slot,
	add_accounts = add_accounts,
})
