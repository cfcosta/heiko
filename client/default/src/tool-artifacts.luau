--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function format_diff_stat(edit: heiko.ToolEditCard): string
	if edit.created then
		return string.format("new +%d", edit.added)
	end
	return string.format("+%d -%d", edit.added, edit.removed)
end

local function render_edit_card(
	edit: heiko.ToolEditCard,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local header_parts: { heiko.Piece } = {
		ui.style(ui.badge(edit.tool), { tone = "info" }),
		ui.style(ui.text(edit.root_label), { text = "caption" }),
		ui.style(ui.text(edit.display_path), { text = "body" }),
	}

	if edit.diff_slot ~= nil or edit.added > 0 or edit.removed > 0 or edit.created then
		table.insert(
			header_parts,
			ui.style(ui.text(format_diff_stat(edit)), { text = "caption" })
		)
	end

	if edit.can_open then
		table.insert(
			header_parts,
			ui.style(
				ui.button(
					"Open",
					nav.tool_artifacts({
						kind = "open_resource",
						resource_id = edit.resource_id,
					}),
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
			ui.style(ui.text(edit.unavailable), { text = "caption", tone = "bad" })
		)
	end

	return ui.style(ui.stack(sections), { spacing = "small" })
end

local function find_edit(view: heiko.ToolArtifacts?, call_id: string): heiko.ToolEditCard?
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
	row: heiko.ToolArtifactRow,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local sections: { heiko.Piece } = {
		ui.style(
			ui.button(
				row.title,
				nav.tool_artifacts({
					kind = "select_artifact",
					artifact_id = row.artifact_id,
				}),
				"tool-artifact-select-" .. row.artifact_id
			),
			{ selected = row.selected, accessible_name = row.title }
		),
		ui.style(ui.text(row.meta), { text = "caption" }),
	}

	if row.error ~= nil and row.error ~= "" then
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
	elseif row.preview_text ~= nil and row.preview_text ~= "" then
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
			ui.style(ui.text(row.preview_text), { text = "caption" })
		)
	end

	local actions: { heiko.Piece } = {}
	if row.kind ~= "unavailable" then
		local offset = row.next_offset or 0
		table.insert(
			actions,
			ui.button(
				"Preview",
				nav.tool_artifacts({
					kind = "preview_artifact",
					artifact_id = row.artifact_id,
					offset = offset,
					encoding = "utf8",
				}),
				"tool-artifact-preview-" .. row.artifact_id
			)
		)
		table.insert(
			actions,
			ui.button(
				"Base64",
				nav.tool_artifacts({
					kind = "preview_artifact",
					artifact_id = row.artifact_id,
					offset = offset,
					encoding = "base64",
				}),
				"tool-artifact-base64-" .. row.artifact_id
			)
		)
	end
	if row.can_open then
		table.insert(
			actions,
			ui.button(
				"Open",
				nav.tool_artifacts({
					kind = "open_resource",
					resource_id = row.artifact_id,
				}),
				"tool-artifact-open-" .. row.artifact_id
			)
		)
	end
	if #actions > 0 then
		table.insert(sections, ui.style(ui.row(actions), { spacing = "small", align = "center" }))
	end

	return ui.style(ui.stack(sections), { spacing = "small" })
end

local function render_inspector(
	view: heiko.ToolArtifacts,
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
			ui.style(ui.text("No artifacts granted."), { text = "caption" })
		)
	else
		for _, row in view.artifacts do
			table.insert(items, render_artifact_row(row, nav, children))
		end
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render(
	view: heiko.ToolArtifacts,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local sections: { heiko.Piece } = {}
	for _, edit in view.edits do
		table.insert(sections, render_edit_card(edit, nav, children))
	end
	table.insert(sections, render_inspector(view, nav, children))
	return ui.style(ui.stack(sections), { spacing = "small" })
end

return table.freeze({
	render = render,
	render_edit_card = render_edit_card,
	find_edit = find_edit,
	render_inspector = render_inspector,
})
