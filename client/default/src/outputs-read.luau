--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local function format_size(bytes: number): string
	if bytes < 1000 then
		return string.format("%d B", bytes)
	elseif bytes < 1000 * 1000 then
		return string.format("%.1f KB", bytes / 1000)
	end
	return string.format("%.1f MB", bytes / (1000 * 1000))
end

local function render_row(
	row: heiko.OutputsReadRow,
	view: heiko.OutputsRead,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local select_btn = ui.style(
		ui.button(
			row.display_name,
			nav.outputs_read({ kind = "select", key = row.key, revision = view.revision }),
			"output-select-" .. row.key
		),
		{ selected = view.selected_key == row.key }
	)

	local meta_text = string.format("%s · %s · Run %s", row.path, format_size(row.size_bytes), row.run)
	if row.version > 1 then
		meta_text ..= " · v" .. tostring(row.version)
	end
	local meta_piece = kit.caption(meta_text)

	local open_btn = ui.button(
		"Open run",
		nav.outputs_read({ kind = "open_run", key = row.key, run = row.run, revision = view.revision }),
		"output-open-" .. row.key
	)

	local pieces: { heiko.Piece } = if compact
		then { select_btn, meta_piece }
		else { kit.row({ select_btn, open_btn }, "small"), meta_piece }

	local note = kit.non_empty(row.safe_note)
	if note then
		table.insert(pieces, kit.caption(note))
	end
	if row.saved.kind == "saved" then
		table.insert(pieces, kit.caption("Saved to " .. row.saved.label, "good"))
	end
	if compact then
		table.insert(pieces, open_btn)
	end

	return kit.stack(pieces, "none")
end

local function render(
	view: heiko.OutputsRead,
	window: heiko.Window,
	nav: heiko.Navigation
): heiko.Piece
	local compact = window.viewport.width < 720
	local badges: { heiko.Piece }? = if view.stale or view.phase == "cached"
		then { ui.badge("Offline · showing cached outputs", false) }
		else nil
	local header = kit.page_header({ title = "Outputs", badges = badges })

	if view.phase == "loading" then
		return ui.with_header(header, ui.text("Loading outputs…"))
	end
	if view.phase == "denied" then
		return ui.with_header(header, ui.style(ui.text("Outputs are unavailable for this project."), { tone = "neutral" }))
	end
	if #view.items == 0 then
		return ui.with_header(header, ui.style(ui.text("No run has handed over an output yet."), { tone = "neutral" }))
	end

	local body_items: { heiko.Piece } = {}
	for _, row in view.items do
		table.insert(body_items, render_row(row, view, compact, nav))
	end

	if view.page > 0 or view.has_more then
		local pager: { heiko.Piece } = {}
		if view.page > 0 then
			table.insert(pager, ui.button("Previous", nav.outputs_read({ kind = "prev_page", revision = view.revision }), "outputs-prev-page"))
		end
		table.insert(pager, kit.caption(string.format("Page %d", view.page + 1)))
		if view.has_more then
			table.insert(pager, ui.button("Next", nav.outputs_read({ kind = "next_page", revision = view.revision }), "outputs-next-page"))
		end
		table.insert(body_items, kit.row(pager, "small"))
	end

	return ui.with_header(header, kit.stack(body_items, "small"))
end

return table.freeze({ render = render })
