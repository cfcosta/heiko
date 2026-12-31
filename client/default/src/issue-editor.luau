--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui

export type View = {
	id: string,
	heading: string,
	status: { kind: "missing_title" | "ready" | "saving" } | { kind: "failed", message: string },
}

local function render(editor: View, children: heiko.RootChildren): heiko.Piece
	local status = editor.status
	local actions: { heiko.Piece } = {}
	if status.kind == "saving" then
		table.insert(actions, kit.caption("Saving…"))
	else
		table.insert(
			actions,
			ui.style(
				ui.button("Cancel", kit.dispatch({ kind = "issue_editor_cancel", id = editor.id }), "issue-edit-cancel"),
				{ variant = "secondary" }
			)
		)
		if status.kind ~= "missing_title" then
			table.insert(
				actions,
				ui.style(
					ui.button("Save", kit.dispatch({ kind = "issue_editor_save", id = editor.id }), "issue-edit-save"),
					{ variant = "primary" }
				)
			)
		end
	end

	local fields: { heiko.Piece } = {
		kit.caption("Title"),
		children["issue-edit-title"],
		kit.caption("Description"),
		children["issue-edit-description"],
	}
	if status.kind == "failed" then
		table.insert(fields, kit.caption(status.message, "bad"))
	end
	table.insert(fields, ui.style(ui.row(actions), { spacing = "small", justify = "end", align = "center" }))
	return ui.with_header(kit.heading(editor.heading), ui.style(ui.stack(fields), { spacing = "small", max_width = 760 }))
end

return table.freeze({ render = render })
