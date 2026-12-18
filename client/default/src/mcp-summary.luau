--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local labels: { [heiko.McpServerStatus]: string } = {
	off = "Disabled",
	idle = "Not started",
	connecting = "Connecting",
	connected = "Connected",
	disconnected = "Disconnected",
	failed = "Failed",
	needs_sign_in = "Needs sign-in",
	needs_approval = "Pending approval",
}

local function server_mark(status: heiko.McpServerStatus): string
	if status == "connected" then
		return "done"
	elseif status == "connecting" then
		return "working"
	elseif status == "failed" then
		return "failed"
	elseif status == "needs_sign_in" or status == "needs_approval" then
		return "ask"
	end
	return "idle"
end

local function server_tone(status: heiko.McpServerStatus): "neutral" | "good" | "warn" | "bad" | "info"
	if status == "connected" then
		return "good"
	elseif status == "connecting" then
		return "info"
	elseif status == "failed" then
		return "bad"
	elseif status == "needs_sign_in" or status == "needs_approval" then
		return "warn"
	end
	return "neutral"
end

local function is_armed(row: heiko.McpRowCapabilities, pending: heiko.McpPendingRemoval?): boolean
	if pending == nil then
		return false
	end
	return pending.server_id == row.server_id
		and pending.name == row.name
		and pending.entry_hash == row.entry_hash
end

local function inline_actions(
	server: heiko.McpServer,
	editor: heiko.McpEditor?,
	actions: heiko.McpActions?,
	row_caps: heiko.McpRowCapabilities?,
	is_editable: boolean
): { heiko.Piece }
	local buttons: { heiko.Piece } = {}

	if actions ~= nil and row_caps ~= nil then
		if not actions.offline and row_caps.can_connect then
			table.insert(
				buttons,
				ui.style(
					ui.button(
						"Reconnect",
						({
							kind = "mcp_actions_connect",
							server_id = row_caps.server_id,
							scope = actions.scope,
						} :: any),
						"mcp-connect:" .. row_caps.name
					),
					{ variant = "ghost" }
				)
			)
		end

		if not actions.offline and row_caps.can_authorize then
			table.insert(
				buttons,
				ui.style(
					ui.button(
						if row_caps.signed_in then "Sign in again" else "Sign in",
						({
							kind = "mcp_actions_authorize",
							server_id = row_caps.server_id,
							scope = actions.scope,
						} :: any),
						"mcp-authorize:" .. row_caps.name
					),
					{ variant = "secondary" }
				)
			)
		end
	end

	if editor ~= nil and is_editable then
		table.insert(
			buttons,
			ui.style(
				ui.button(
					"Edit",
					({
						kind = "mcp_editor_open_edit",
						scope = editor.scope,
						name = server.name,
					} :: any),
					"mcp-editor-open-edit-" .. server.name
				),
				-- Every row draws "Edit": the name says which server.
				{ variant = "ghost", accessible_name = "Edit " .. server.name }
			)
		)
	end

	if actions ~= nil and row_caps ~= nil then
		if not actions.offline and row_caps.can_toggle then
			table.insert(
				buttons,
				ui.style(
					ui.button(
						if row_caps.enabled then "Disable" else "Enable",
						({
							kind = "mcp_actions_toggle_enable",
							server_id = row_caps.server_id,
							scope = actions.scope,
							enabled = not row_caps.enabled,
						} :: any),
						"mcp-toggle:" .. row_caps.name
					),
					{ variant = "ghost" }
				)
			)
		end

		if is_armed(row_caps, actions.pending_removal) then
			if not actions.offline and row_caps.can_remove then
				table.insert(
					buttons,
					ui.style(
						ui.button(
							"Remove it",
							({
								kind = "mcp_actions_confirm_remove",
								server_id = row_caps.server_id,
								name = row_caps.name,
								scope = actions.scope,
								entry_hash = row_caps.entry_hash,
							} :: any),
							"mcp-confirm-remove:" .. row_caps.name
						),
						{ variant = "danger" }
					)
				)
			end
			table.insert(
				buttons,
				ui.style(
					ui.button(
						"Cancel removal",
						({
							kind = "mcp_actions_cancel_remove",
							scope = actions.scope,
						} :: any),
						"mcp-cancel-remove:" .. row_caps.name
					),
					{ variant = "ghost" }
				)
			)
		elseif not actions.offline and row_caps.can_remove then
			table.insert(
				buttons,
				ui.style(
					ui.button(
						"Remove",
						({
							kind = "mcp_actions_arm_remove",
							server_id = row_caps.server_id,
							scope = actions.scope,
						} :: any),
						"mcp-remove:" .. row_caps.name
					),
					{ variant = "ghost" }
				)
			)
		end
	end

	return buttons
end

-- A row's name, status and actions do not fit on one line below this
-- window width (six actions while a removal is armed), so the actions go
-- under the name, a few per line.
local STACK_BELOW = 1000
local TOUCH_BELOW = 720
local ACTIONS_PER_LINE = 3

-- List rows have one fixed height: enough for the row with the most
-- lines of actions.
local function stacked_row_height(action_lines: number, touch: boolean): number
	if action_lines == 0 then
		return 56
	end
	local line = if touch then 48 else 32
	return 40 + action_lines * line
end

local function server_piece(
	server: heiko.McpServer,
	editor: heiko.McpEditor?,
	actions: heiko.McpActions?,
	row_caps: heiko.McpRowCapabilities?,
	is_editable: boolean,
	stacked: boolean
): heiko.Piece
	local left: { heiko.Piece } = {
		ui.style(ui.text(server.name), { text = "body", mark = server_mark(server.status) }),
		ui.style(ui.text(labels[server.status]), { text = "caption", tone = server_tone(server.status) }),
	}
	if server.inherited then
		table.insert(left, ui.badge("Inherited"))
	elseif server.source == "repository" then
		table.insert(left, ui.badge("Repository"))
	end
	if server.tools > 0 then
		table.insert(
			left,
			ui.style(
				ui.text(tostring(server.tools) .. (if server.tools == 1 then " tool" else " tools")),
				{ text = "caption" }
			)
		)
	end

	local left_row = ui.style(ui.row(left), { spacing = "small", align = "center" })
	local buttons = inline_actions(server, editor, actions, row_caps, is_editable)
	-- The name sits at the same place in the row with and without actions,
	-- so a row keeps its identity when its actions go away (offline).
	if stacked then
		local lines: { heiko.Piece } = { left_row }
		for _, line in kit.chunk_rows(buttons, ACTIONS_PER_LINE, "small") do
			table.insert(lines, line)
		end
		return ui.style(ui.stack(lines), { spacing = "small" })
	end
	local cells: { heiko.Piece } = { left_row }
	if #buttons > 0 then
		table.insert(cells, ui.style(ui.row(buttons), { spacing = "small", align = "center" }))
	end
	return ui.style(ui.row(cells), { justify = "between", align = "center", spacing = "normal" })
end

local function scope_label(summary: heiko.McpSummary, window: heiko.Window?): string
	if summary.scope.kind == "global" then
		return "Global"
	end
	local nav: any = if window ~= nil then (window :: any).navigation else nil
	local target: any = (summary.scope :: any).project
	if (type(target) ~= "string" or #target == 0) and nav ~= nil then
		target = nav.project
	end
	if type(target) == "string" and #target > 0 then
		if nav ~= nil and type(nav.projects) == "table" then
			for _, project in nav.projects do
				if project.id == target and type(project.name) == "string" and #project.name > 0 then
					return project.name
				end
			end
		end
		return target
	end
	return "Project"
end

local function render(
	summary: heiko.McpSummary,
	viewport: heiko.VirtualViewport?,
	management: heiko.Piece?,
	editor: heiko.McpEditor?,
	actions: heiko.McpActions?,
	_navigation: heiko.Navigation?,
	viewport_width: number?,
	window: heiko.Window?
): heiko.Piece
	local stacked = viewport_width ~= nil and viewport_width < STACK_BELOW
	local touch = viewport_width ~= nil and viewport_width < TOUCH_BELOW
	local scope_text = scope_label(summary, window)
	local title_group = ui.style(
		ui.row({
			ui.style(ui.text(scope_text), { text = "caption" }),
			ui.style(ui.text("/"), { text = "caption" }),
			kit.heading("MCP servers"),
		}),
		{ spacing = "small", align = "center" }
	)

	local header_actions: { heiko.Piece } = {}
	if editor ~= nil and editor.mode == nil then
		table.insert(
			header_actions,
			ui.style(
				ui.button(
					"Add a server",
					({
						kind = "mcp_editor_open_add",
						scope = editor.scope,
					} :: any),
					"mcp-editor-open-add"
				),
				{ variant = "secondary", icon = "plus" }
			)
		)
	end
	if management ~= nil then
		table.insert(header_actions, management)
	end

	local header_top: heiko.Piece = if #header_actions == 0
		then title_group
		elseif touch then ui.style(
			ui.stack({
				title_group,
				ui.style(ui.row(header_actions), { spacing = "small", align = "center" }),
			}),
			{ spacing = "small" }
		)
		else ui.style(
			ui.row({
				title_group,
				ui.style(ui.row(header_actions), { spacing = "small", align = "center" }),
			}),
			{ justify = "between", align = "center", spacing = "normal" }
		)

	-- Notes go under the title, not around the list: the list and its rows
	-- stay at the same place when a note comes or goes.
	local header_lines: { heiko.Piece } = { header_top }
	if editor ~= nil and editor.mode == nil and editor.phase.kind == "saved" then
		table.insert(
			header_lines,
			ui.style(ui.text("Saved MCP server configuration."), { text = "caption", tone = "good" })
		)
	end
	if summary.phase == "cached" then
		table.insert(header_lines, ui.badge("Offline · showing last known status"))
	end
	local header: heiko.Piece = if #header_lines == 1
		then header_top
		else ui.style(ui.stack(header_lines), { spacing = "small" })

	local actions_by_name: { [string]: heiko.McpRowCapabilities } = {}
	if actions ~= nil then
		for _, row in actions.rows do
			actions_by_name[row.name] = row
		end
	end
	local editable_by_name: { [string]: boolean } = {}
	if editor ~= nil then
		for _, name in editor.editable_servers do
			editable_by_name[name] = true
		end
	end

	local body: heiko.Piece
	if summary.phase == "loading" then
		body = ui.style(ui.text("Loading MCP servers…"), { text = "caption" })
	elseif summary.phase == "denied" then
		body = ui.style(ui.text("Access to these MCP servers was denied."), { text = "caption", tone = "bad" })
	elseif summary.phase == "too_many_servers" then
		body = ui.style(ui.text("There are too many MCP servers to show here."), { text = "caption", tone = "warn" })
	else
		local row_height = 56
		if stacked then
			for _, entry in summary.servers do
				local count = #inline_actions(
					entry,
					editor,
					actions,
					actions_by_name[entry.name],
					editable_by_name[entry.name] == true
				)
				row_height = math.max(
					row_height,
					stacked_row_height(math.ceil(count / ACTIONS_PER_LINE), touch)
				)
			end
		end
		body = kit.virtual_list({
			key = "mcp",
			count = #summary.servers,
			revision = summary.revision,
			row_height = row_height,
			start = 0,
			rows = summary.servers,
			viewport = viewport,
			empty = ui.style(ui.text("No MCP servers configured"), { text = "caption" }),
			locate = function(id: string)
				for index, row in summary.servers do
					if row.id == id then
						return index - 1
					end
				end
				return nil
			end,
			render_row = function(entry: heiko.McpServer)
				return {
					id = entry.id,
					content = server_piece(
						entry,
						editor,
						actions,
						actions_by_name[entry.name],
						editable_by_name[entry.name] == true,
						stacked
					),
				}
			end,
		})
	end

	return ui.with_header(header, body)
end

return table.freeze({ render = render })
