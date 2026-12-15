--!strict

local heiko = require("heiko")
local ui = heiko.ui

export type AttachmentSummary = {
	id: string,
	label: string,
	size_label: string,
	mime_type: string,
	dimensions: { [number]: number }?,
	preview_mount: string?,
}

export type MediaView = {
	revision: string,
	draft_key: string,
	supported: boolean,
	attachments: { [number]: AttachmentSummary },
}

local function render_chip(
	item: any,
	supported: boolean,
	can_act: boolean,
	children: { [string]: heiko.Piece }?
): heiko.Piece
	local parts: { heiko.Piece } = {}

	if type(item.preview_mount) == "string" and #item.preview_mount > 0 and children ~= nil then
		local preview = children[item.preview_mount]
		if preview ~= nil then
			table.insert(parts, preview)
		end
	end

	if can_act and supported then
		table.insert(
			parts,
			ui.button(
				item.label,
				{ kind = "composer_media_preview", id = item.id },
				"composer-attachment-preview-" .. item.id
			)
		)
	else
		table.insert(parts, ui.style(ui.text(item.label), { text = "body" }))
	end

	if type(item.size_label) == "string" and #item.size_label > 0 then
		table.insert(parts, ui.style(ui.text(item.size_label), { text = "caption" }))
	end

	if can_act then
		table.insert(
			parts,
			ui.button(
				"×",
				{ kind = "composer_media_remove", id = item.id },
				"composer-attachment-remove-" .. item.id
			)
		)
	end

	return {
		piece = "row",
		key = "composer-attachment-" .. item.id,
		children = parts,
	}
end

local function render(
	media_arg: any?,
	compact: boolean,
	bind: any?,
	children: { [string]: heiko.Piece }?,
	window: any?
): heiko.Piece?
	local media = if window and window.state and window.state.composer_media ~= nil
		then window.state.composer_media
		else media_arg
	if media == nil or #media.attachments == 0 then
		return nil
	end

	local can_act = bind ~= nil or (window ~= nil and window.state ~= nil)
	local chips: { heiko.Piece } = {}
	for _, item in ipairs(media.attachments) do
		table.insert(chips, render_chip(item, media.supported, can_act, children))
	end

	local container: heiko.Piece = if compact
		then {
			piece = "stack",
			key = "composer-attachments",
			children = chips,
		}
		else {
			piece = "row",
			key = "composer-attachments",
			children = chips,
		}

	return ui.style(container, { spacing = "small" })
end

return table.freeze({
	render = render,
})
