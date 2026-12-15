--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function is_armed(row: heiko.McpRowCapabilities, pending: heiko.McpPendingRemoval?): boolean
	if pending == nil then
		return false
	end
	return pending.server_id == row.server_id
		and pending.name == row.name
		and pending.entry_hash == row.entry_hash
end

local function render_row(
	row: heiko.McpRowCapabilities,
	view: heiko.McpActions,
	_navigation: heiko.Navigation
): heiko.Piece?
	local buttons: { heiko.Piece } = {}

	if not view.offline and row.can_connect then
		table.insert(
			buttons,
			ui.button(
				"Reconnect",
				{
					kind = "mcp_actions_connect",
					server_id = row.server_id,
					scope = view.scope,
				},
				"mcp-connect:" .. row.name
			)
		)
	end

	if not view.offline and row.can_authorize then
		table.insert(
			buttons,
			ui.button(
				if row.signed_in then "Sign in again" else "Sign in",
				{
					kind = "mcp_actions_authorize",
					server_id = row.server_id,
					scope = view.scope,
				},
				"mcp-authorize:" .. row.name
			)
		)
	end

	if not view.offline and row.can_toggle then
		table.insert(
			buttons,
			ui.button(
				if row.enabled then "Disable" else "Enable",
				{
					kind = "mcp_actions_toggle_enable",
					server_id = row.server_id,
					scope = view.scope,
					enabled = not row.enabled,
				},
				"mcp-toggle:" .. row.name
			)
		)
	end

	if is_armed(row, view.pending_removal) then
		if not view.offline and row.can_remove then
			table.insert(
				buttons,
				ui.button(
					"Remove it",
					{
						kind = "mcp_actions_confirm_remove",
						server_id = row.server_id,
						name = row.name,
						scope = view.scope,
						entry_hash = row.entry_hash,
					},
					"mcp-confirm-remove:" .. row.name
				)
			)
		end
		table.insert(
			buttons,
			ui.button(
				"Cancel removal",
				{
					kind = "mcp_actions_cancel_remove",
					scope = view.scope,
				},
				"mcp-cancel-remove:" .. row.name
			)
		)
	elseif not view.offline and row.can_remove then
		table.insert(
			buttons,
			ui.button(
				"Remove",
				{
					kind = "mcp_actions_arm_remove",
					server_id = row.server_id,
					scope = view.scope,
				},
				"mcp-remove:" .. row.name
			)
		)
	end

	if #buttons == 0 then
		return nil
	end

	return ui.style(ui.row(buttons), { spacing = "small" })
end

local function render(view: heiko.McpActions, navigation: heiko.Navigation): heiko.Piece?
	local items: { heiko.Piece } = {}
	for _, row in view.rows do
		local controls = render_row(row, view, navigation)
		if controls ~= nil then
			table.insert(
				items,
				ui.style(
					ui.stack({
						ui.style(ui.text(row.name), { text = "caption" }),
						controls,
					}),
					{ spacing = "small" }
				)
			)
		end
	end
	if #items == 0 then
		return nil
	end
	return ui.style(ui.stack(items), { spacing = "small" })
end

return table.freeze({
	render = render,
	render_row = render_row,
})
