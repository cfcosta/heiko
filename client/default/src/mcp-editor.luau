--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

local NAME_SLOT = "native/mcp-editor-name"
local ENTRY_SLOT = "native/mcp-editor-entry"

type Server = {
	name: string,
	description: string?,
	origin: string,
	enabled: boolean,
	can_toggle: boolean,
	editable: boolean,
	shared: boolean,
	signed_in: boolean,
	needs_auth: boolean,
	error: string?,
	status: string?,
	tools: number,
	resources: number,
	prompts: number,
}

type Editor = {
	mode: { kind: string, name: string? }?,
	phase: { kind: string, message: string?, token: string? }?,
	removing: { name: string, token: string }?,
	offline: boolean,
	saved: boolean?,
	rows: { Server }?,
	errors: { string }?,
}

local function row(r: Server, offline: boolean, compact: boolean): heiko.Piece
	local function button(label: string, action: string): heiko.Piece
		local accessible = if action == "open_edit" then "Edit " .. r.name else label
		return ui.style(
			ui.button(label, { kind = "mcp_editor_" .. action, name = r.name }, "mcp-" .. action .. "-" .. r.name),
			{ variant = "ghost", accessible_name = accessible }
		)
	end
	local status = if not r.enabled
		then "Disabled"
		elseif not r.shared then "Runs in a checkout"
		else (r.status or "Ready to connect")
	local about = r.origin .. " · " .. status
	if r.status == "connected" then
		about ..= string.format(" · %d tools · %d resources · %d prompts", r.tools, r.resources, r.prompts)
	end
	local lines: { heiko.Piece } = { kit.row({ kit.body(r.name), kit.caption(about) }, "normal", "center") }
	if r.description then
		table.insert(lines, kit.caption(r.description))
	end
	if r.error then
		table.insert(lines, kit.caption(r.error, "bad"))
	end
	local actions: { heiko.Piece } = {}
	if r.editable then
		table.insert(actions, button("Edit", "open_edit"))
	end
	if not offline then
		if r.enabled and r.shared then
			if r.needs_auth then
				table.insert(actions, button("Sign in", "sign_in"))
			else
				table.insert(actions, button(if r.status == nil then "Connect" else "Reconnect", "connect"))
			end
		end
		if r.signed_in then
			table.insert(actions, button("Sign out", "sign_out"))
		end
		if r.can_toggle then
			table.insert(actions, button(if r.enabled then "Disable" else "Enable", "toggle"))
		end
		if r.editable then
			table.insert(actions, button("Remove", "arm_remove"))
		end
	end
	if compact then
		lines[1] = kit.body(r.name)
		table.insert(lines, 2, kit.caption(about))
		if #actions > 0 then
			table.insert(lines, kit.action_row(actions))
		end
		return ui.style(ui.stack(lines), { surface = "table_row", spacing = "none" })
	end
	local parts: { heiko.Piece } = { ui.style(ui.stack(lines), { spacing = "none", grow = true }) }
	if #actions > 0 then
		table.insert(parts, kit.action_row(actions))
	end
	return ui.style(ui.row(parts), { surface = "table_row", spacing = "normal", align = "center" })
end

local function render(
	editor: Editor,
	window: heiko.Window,
	_nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local items: { heiko.Piece } = {}
	local removing = editor.removing
	if removing then
		table.insert(items, kit.heading("Remove " .. removing.name .. "?"))
		table.insert(items, kit.body("This removes the server from Heiko’s settings."))
		if not editor.offline then
			table.insert(
				items,
				kit.confirm_row({
					confirm_label = "Confirm removal",
					on_confirm = kit.dispatch({ kind = "mcp_editor_remove", request_token = removing.token }),
					confirm_key = "mcp-remove",
					confirm_variant = "danger",
					cancel_label = "Cancel",
					on_cancel = kit.dispatch({ kind = "mcp_editor_cancel" }),
					cancel_key = "mcp-cancel",
				})
			)
		else
			table.insert(items, kit.button("Cancel", kit.dispatch({ kind = "mcp_editor_cancel" }), "mcp-cancel"))
		end
		return kit.stack(items, "small")
	end
	if editor.mode == nil then
		local compact = window.viewport.width < 720
		local add_btn = kit.button(
			"Add a server",
			kit.dispatch({ kind = "mcp_editor_open_add" }),
			"mcp-editor-open-add",
			"secondary"
		)
		local head: heiko.Piece
		if compact then
			head = kit.row({ add_btn }, "small", "center")
		else
			head = kit.page_header({
				title = "MCP servers",
				actions = { add_btn },
				compact = false,
			})
		end
		if editor.saved then
			table.insert(items, kit.caption("Saved MCP server configuration.", "good"))
		end
		for _, message in editor.errors or {} do
			table.insert(items, kit.caption(message, "bad"))
		end
		local rows = editor.rows or {}
		if #rows == 0 and #(editor.errors or {}) == 0 then
			table.insert(items, kit.empty_state("No MCP servers configured. Add one to connect external tools."))
		end
		for _, r in rows do
			table.insert(items, row(r, editor.offline, compact))
		end
		return ui.with_header(head, kit.stack(items, "none"))
	end

	local mode = editor.mode
	local heading = if mode.kind == "add" then "Add server" else ("Edit server · " .. assert(mode.name))
	table.insert(items, kit.heading(heading))

	if editor.offline then
		table.insert(items, ui.badge("Offline · saving unavailable", true))
	end

	if mode.kind == "add" then
		local name_field = children[NAME_SLOT]
		if name_field then
			table.insert(items, kit.caption("Server name"))
			table.insert(items, name_field)
		end
	end

	local entry_field = children[ENTRY_SLOT]
	if entry_field then
		table.insert(items, kit.caption("Server configuration (JSON)"))
		table.insert(items, entry_field)
	end

	local phase = assert(editor.phase)
	if phase.kind == "invalid" and phase.message then
		table.insert(items, kit.caption(phase.message, "bad"))
	end
	local actions: { heiko.Piece } = {}

	if phase.kind == "saving" then
		table.insert(items, kit.caption("Saving…", "info"))
	elseif phase.kind == "confirming" then
		if not editor.offline and type(phase.token) == "string" and #phase.token > 0 then
			return ui.with_footer(
				kit.stack(items, "small"),
				kit.confirm_row({
					prompt = "Save this server in Heiko’s settings?",
					prompt_tone = "info",
					confirm_label = "Confirm save",
					on_confirm = kit.dispatch({
						kind = "mcp_editor_confirm_save",
						request_token = phase.token,
					}),
					confirm_key = "mcp-editor-confirm-save",
					cancel_label = "Cancel",
					on_cancel = kit.dispatch({ kind = "mcp_editor_cancel" }),
					cancel_key = "mcp-editor-cancel",
				})
			)
		end
		table.insert(items, kit.caption("Save this server in Heiko’s settings?", "info"))
	elseif phase.kind == "rejected" then
		table.insert(items, ui.style(ui.text(assert(phase.message)), { tone = "bad" }))
		if not editor.offline then
			table.insert(
				actions,
				ui.button("Retry save", {
					kind = "mcp_editor_retry_save",
				}, "mcp-editor-retry-save")
			)
		end
	else
		if not editor.offline then
			table.insert(
				actions,
				ui.button("Save", {
					kind = "mcp_editor_request_save",
				}, "mcp-editor-save")
			)
		end
	end

	table.insert(
		actions,
		ui.button("Cancel", {
			kind = "mcp_editor_cancel",
		}, "mcp-editor-cancel")
	)

	return ui.with_footer(kit.stack(items, "small"), kit.row(actions, "small"))
end

return table.freeze({
	NAME_SLOT = NAME_SLOT,
	ENTRY_SLOT = ENTRY_SLOT,
	render = render,
})
