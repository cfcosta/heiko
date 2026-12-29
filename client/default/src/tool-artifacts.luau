--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

type ToolEditCard = {
	call_id: string, tool: "edit" | "write", resource_id: string, display_path: string, root_label: string,
	added: number, removed: number, created: boolean, diff_slot: string?, unavailable: string?, can_open: boolean,
}
type ToolArtifactRow = {
	artifact_id: string, title: string, meta: string, kind: "text" | "image" | "binary" | "unavailable",
	preview_text: string?, preview_offset: number, next_offset: number?, image_slot: string?,
	error: string?, selected: boolean, can_open: boolean,
}
type ToolArtifacts = {
	edits: { ToolEditCard }, artifact_count: number, artifacts: { ToolArtifactRow }, grant_error: string?,
}

local function format_diff_stat(edit: ToolEditCard): string
	if edit.created then
		return string.format("new +%d", edit.added)
	end
	return string.format("+%d -%d", edit.added, edit.removed)
end

local function render_edit_card(
	edit: ToolEditCard,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local header_parts: { heiko.Piece } = {
		ui.style(ui.badge(edit.tool), { tone = "info" }),
		kit.caption(edit.root_label),
		kit.body(edit.display_path),
	}

	if edit.diff_slot ~= nil or edit.added > 0 or edit.removed > 0 or edit.created then
		table.insert(
			header_parts,
			kit.caption(format_diff_stat(edit))
		)
	end

	if edit.can_open then
		table.insert(
			header_parts,
			ui.style(
				ui.button(
					"Open",
					{
						kind = "tool_artifacts_open_resource",
						resource_id = edit.resource_id,
					},
					"tool-edit-open-" .. edit.call_id
				),
				{ accessible_name = "Open " .. edit.root_label .. "/" .. edit.display_path }
			)
		)
	end

	local sections: { heiko.Piece } = {
		ui.style(ui.row(header_parts), { spacing = "small", align = "center" }),
	}

	if edit.diff_slot ~= nil then
		local diff_mount = children[edit.diff_slot]
		if diff_mount ~= nil then
			table.insert(sections, diff_mount)
		end
	end

	if edit.unavailable ~= nil and edit.unavailable ~= "" then
		table.insert(
			sections,
			kit.caption(edit.unavailable, "bad")
		)
	end

	return kit.stack(sections, "small")
end

local function find_edit(view: ToolArtifacts?, call_id: string): ToolEditCard?
	if view == nil then
		return nil
	end
	for _, edit in view.edits do
		if edit.call_id == call_id then
			return edit
		end
	end
	return nil
end

local function render_artifact_row(
	row: ToolArtifactRow,
	_nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local sections: { heiko.Piece } = {
		ui.style(
			ui.button(
				row.title,
				{
					kind = "tool_artifacts_select",
					artifact_id = row.artifact_id,
				},
				"tool-artifact-select-" .. row.artifact_id
			),
			{ selected = row.selected, accessible_name = row.title }
		),
		kit.caption(row.meta),
	}

	if type(row.error) == "string" and #row.error > 0 then
		table.insert(
			sections,
			ui.style(
				ui.text("Artifact unavailable: " .. row.error),
				{ text = "caption", tone = "bad" }
			)
		)
	end

	if row.kind == "image" and row.image_slot ~= nil then
		local image_mount = children[row.image_slot]
		if image_mount ~= nil then
			table.insert(sections, image_mount)
		end
	elseif type(row.preview_text) == "string" and #row.preview_text > 0 then
		if row.preview_offset > 0 then
			table.insert(
				sections,
				ui.style(
					ui.text(string.format("offset %d B", row.preview_offset)),
					{ text = "caption" }
				)
			)
		end
		table.insert(
			sections,
			kit.caption(row.preview_text)
		)
	end

	local actions: { heiko.Piece } = {}
	if row.kind ~= "unavailable" then
		local offset = row.next_offset or 0
		table.insert(
			actions,
			ui.button(
				"Preview",
				{
					kind = "tool_artifacts_preview",
					artifact_id = row.artifact_id,
					offset = offset,
					encoding = "utf8",
				},
				"tool-artifact-preview-" .. row.artifact_id
			)
		)
		table.insert(
			actions,
			ui.button(
				"Base64",
				{
					kind = "tool_artifacts_preview",
					artifact_id = row.artifact_id,
					offset = offset,
					encoding = "base64",
				},
				"tool-artifact-base64-" .. row.artifact_id
			)
		)
	end
	if row.can_open then
		table.insert(
			actions,
			ui.button(
				"Open",
				{
					kind = "tool_artifacts_open_resource",
					resource_id = row.artifact_id,
				},
				"tool-artifact-open-" .. row.artifact_id
			)
		)
	end
	if #actions > 0 then
		table.insert(sections, ui.style(ui.row(actions), { spacing = "small", align = "center" }))
	end

	return kit.stack(sections, "small")
end

local function render_inspector(
	view: ToolArtifacts,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local items: { heiko.Piece } = {
		ui.style(
			ui.text(string.format("Artifacts · %d", view.artifact_count)),
			{ text = "heading" }
		),
	}

	if view.grant_error ~= nil and view.grant_error ~= "" then
		table.insert(
			items,
			ui.style(
				ui.text("Artifact unavailable: " .. view.grant_error),
				{ text = "caption", tone = "bad" }
			)
		)
	end

	if #view.artifacts == 0 then
		table.insert(
			items,
			kit.caption("No artifacts granted.")
		)
	else
		for _, row in view.artifacts do
			table.insert(items, render_artifact_row(row, nav, children))
		end
	end

	return kit.stack(items, "small")
end

local function render(
	view: ToolArtifacts,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local sections: { heiko.Piece } = {}
	for _, edit in view.edits do
		table.insert(sections, render_edit_card(edit, nav, children))
	end
	table.insert(sections, render_inspector(view, nav, children))
	return kit.stack(sections, "small")
end

return table.freeze({
	render = render,
	render_edit_card = render_edit_card,
	find_edit = find_edit,
	render_inspector = render_inspector,
})
