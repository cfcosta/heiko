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
	navigation: heiko.Navigation
): heiko.Piece?
	local buttons: { heiko.Piece } = {}

	if not view.offline and row.can_connect then
		table.insert(
			buttons,
			ui.button(
				"Reconnect",
				navigation.mcp_actions({
					kind = "connect",
					server_id = row.server_id,
					scope = view.scope,
					revision = view.revision,
				}),
				"mcp-connect:" .. row.name
			)
		)
	end

	if not view.offline and row.can_authorize then
		table.insert(
			buttons,
			ui.button(
				if row.signed_in then "Sign in again" else "Sign in",
				navigation.mcp_actions({
					kind = "authorize",
					server_id = row.server_id,
					scope = view.scope,
					revision = view.revision,
				}),
				"mcp-authorize:" .. row.name
			)
		)
	end

	if not view.offline and row.can_toggle then
		table.insert(
			buttons,
			ui.button(
				if row.enabled then "Disable" else "Enable",
				navigation.mcp_actions({
					kind = "toggle_enable",
					server_id = row.server_id,
					scope = view.scope,
					enabled = not row.enabled,
					revision = view.revision,
				}),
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
					navigation.mcp_actions({
						kind = "confirm_remove",
						server_id = row.server_id,
						name = row.name,
						scope = view.scope,
						entry_hash = row.entry_hash,
						revision = view.revision,
					}),
					"mcp-confirm-remove:" .. row.name
				)
			)
		end
		table.insert(
			buttons,
			ui.button(
				"Cancel removal",
				navigation.mcp_actions({
					kind = "cancel_remove",
					scope = view.scope,
					revision = view.revision,
				}),
				"mcp-cancel-remove:" .. row.name
			)
		)
	elseif not view.offline and row.can_remove then
		table.insert(
			buttons,
			ui.button(
				"Remove",
				navigation.mcp_actions({
					kind = "arm_remove",
					server_id = row.server_id,
					scope = view.scope,
					revision = view.revision,
				}),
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
