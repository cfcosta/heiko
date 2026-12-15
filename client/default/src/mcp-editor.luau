--!strict

local heiko = require("heiko")
local ui = heiko.ui

local NAME_SLOT = "native/mcp-editor-name"
local ENTRY_SLOT = "native/mcp-editor-entry"

local function scope_label(scope: heiko.McpEditorScope): string
	if scope.kind == "global" then
		return "Global scope"
	end
	return "Project scope: " .. scope.project
end

local function render(
	editor: heiko.McpEditor,
	_nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local items: { heiko.Piece } = {}

	if editor.mode == nil then
		local bar: { heiko.Piece } = {
			ui.button(
				"Add a server",
				{
					kind = "mcp_editor_open_add",
					scope = editor.scope,
				},
				"mcp-editor-open-add"
			),
		}
		for _, name in editor.editable_servers do
			table.insert(
				bar,
				ui.button(
					"Edit " .. name,
					{
						kind = "mcp_editor_open_edit",
						scope = editor.scope,
						name = name,
					},
					"mcp-editor-open-edit-" .. name
				)
			)
		end
		table.insert(items, ui.style(ui.row(bar), { spacing = "small" }))
		if editor.phase.kind == "saved" then
			table.insert(
				items,
				ui.style(ui.text("Saved MCP server configuration."), { text = "caption", tone = "good" })
			)
		end
		return ui.style(ui.stack(items), { spacing = "small" })
	end

	local mode = editor.mode
	local heading = if mode.kind == "add" then "Add server" else ("Edit server · " .. mode.name)
	table.insert(items, ui.style(ui.text(heading), { text = "heading" }))
	table.insert(items, ui.style(ui.text(scope_label(editor.scope)), { text = "caption" }))

	if editor.offline then
		table.insert(items, ui.badge("Offline · saving unavailable", true))
	end

	if mode.kind == "add" then
		local name_field = children[NAME_SLOT]
		if name_field then
			table.insert(items, ui.style(ui.text("Server name"), { text = "caption" }))
			table.insert(items, name_field)
		end
	end

	local entry_slot = if type(editor.native_editor_slot) == "string" and #editor.native_editor_slot > 0
		then editor.native_editor_slot
		else ENTRY_SLOT
	local entry_field = children[entry_slot]
	if entry_field then
		table.insert(items, ui.style(ui.text("Server configuration (JSON)"), { text = "caption" }))
		table.insert(items, entry_field)
	end

	if type(editor.validation_error) == "string" and #editor.validation_error > 0 then
		table.insert(items, ui.style(ui.text(editor.validation_error), { tone = "bad" }))
	end

	local phase = editor.phase
	local actions: { heiko.Piece } = {}

	if phase.kind == "saving" then
		table.insert(
			items,
			ui.style(ui.text("Saving…"), { text = "caption", tone = "info" })
		)
	elseif phase.kind == "confirming" then
		table.insert(
			items,
			ui.style(
				ui.text("Confirm saving this server to " .. scope_label(editor.scope) .. "?"),
				{ text = "caption", tone = "info" }
			)
		)
		if not editor.offline and type(editor.request_token) == "string" and #editor.request_token > 0 then
			table.insert(
				actions,
				ui.button(
					"Confirm save",
					{
						kind = "mcp_editor_confirm_save",
						scope = editor.scope,
						request_token = editor.request_token,
						draft_version = editor.draft_version,
					},
					"mcp-editor-confirm-save"
				)
			)
		end
	elseif phase.kind == "rejected" then
		table.insert(items, ui.style(ui.text(phase.message), { tone = "bad" }))
		if not editor.offline then
			table.insert(
				actions,
				ui.button(
					"Retry save",
					{
						kind = "mcp_editor_retry_save",
						scope = editor.scope,
						draft_version = editor.draft_version,
					},
					"mcp-editor-retry-save"
				)
			)
		end
	else
		if not editor.offline then
			table.insert(
				actions,
				ui.button(
					"Save",
					{
						kind = "mcp_editor_request_save",
						scope = editor.scope,
						draft_version = editor.draft_version,
					},
					"mcp-editor-save"
				)
			)
		end
	end

	table.insert(
		actions,
		ui.button(
			"Cancel",
			{
				kind = "mcp_editor_cancel",
				scope = editor.scope,
			},
			"mcp-editor-cancel"
		)
	)

	return ui.with_footer(
		ui.style(ui.stack(items), { spacing = "small" }),
		ui.style(ui.row(actions), { spacing = "small" })
	)
end

return table.freeze({
	NAME_SLOT = NAME_SLOT,
	ENTRY_SLOT = ENTRY_SLOT,
	render = render,
})
