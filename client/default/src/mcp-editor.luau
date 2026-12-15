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
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local items: { heiko.Piece } = {}

	if editor.mode == nil then
		local bar: { heiko.Piece } = {
			ui.button(
				"Add a server",
				nav.mcp_editor({
					kind = "open_add",
					scope = editor.scope,
					revision = editor.revision,
				}),
				"mcp-editor-open-add"
			),
		}
		for _, name in editor.editable_servers do
			table.insert(
				bar,
				ui.button(
					"Edit " .. name,
					nav.mcp_editor({
						kind = "open_edit",
						scope = editor.scope,
						name = name,
						revision = editor.revision,
					}),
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

	local entry_slot = editor.native_editor_slot or ENTRY_SLOT
	local entry_field = children[entry_slot]
	if entry_field then
		table.insert(items, ui.style(ui.text("Server configuration (JSON)"), { text = "caption" }))
		table.insert(items, entry_field)
	end

	if editor.validation_error and editor.validation_error ~= "" then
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
		if not editor.offline and editor.request_token and editor.request_token ~= "" then
			table.insert(
				actions,
				ui.button(
					"Confirm save",
					nav.mcp_editor({
						kind = "confirm_save",
						scope = editor.scope,
						request_token = editor.request_token,
						draft_version = editor.draft_version,
						revision = editor.revision,
					}),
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
					nav.mcp_editor({
						kind = "retry_save",
						scope = editor.scope,
						draft_version = editor.draft_version,
						revision = editor.revision,
					}),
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
					nav.mcp_editor({
						kind = "request_save",
						scope = editor.scope,
						draft_version = editor.draft_version,
						revision = editor.revision,
					}),
					"mcp-editor-save"
				)
			)
		end
	end

	table.insert(
		actions,
		ui.button(
			"Cancel",
			nav.mcp_editor({
				kind = "cancel",
				scope = editor.scope,
				revision = editor.revision,
			}),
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
