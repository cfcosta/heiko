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

export type MediaAction =
	{ kind: "remove", id: string }
	| { kind: "preview", id: string }

export type BindMedia = (action: MediaAction) -> heiko.Action

local function render_chip(
	item: AttachmentSummary,
	supported: boolean,
	bind: BindMedia?,
	children: { [string]: heiko.Piece }?
): heiko.Piece
	local parts: { heiko.Piece } = {}

	if item.preview_mount ~= nil and children ~= nil then
		local preview = children[item.preview_mount]
		if preview ~= nil then
			table.insert(parts, preview)
		end
	end

	if bind ~= nil and supported then
		table.insert(
			parts,
			ui.button(
				item.label,
				bind({ kind = "preview", id = item.id }),
				"composer-attachment-preview-" .. item.id
			)
		)
	else
		table.insert(parts, ui.style(ui.text(item.label), { text = "body" }))
	end

	if item.size_label ~= "" then
		table.insert(parts, ui.style(ui.text(item.size_label), { text = "caption" }))
	end

	if bind ~= nil then
		table.insert(
			parts,
			ui.button(
				"×",
				bind({ kind = "remove", id = item.id }),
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
	media: MediaView?,
	compact: boolean,
	bind: BindMedia?,
	children: { [string]: heiko.Piece }?
): heiko.Piece?
	if media == nil or #media.attachments == 0 then
		return nil
	end

	local chips: { heiko.Piece } = {}
	for _, item in ipairs(media.attachments) do
		table.insert(chips, render_chip(item, media.supported, bind, children))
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
