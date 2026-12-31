--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local destination = require("./outputs-destination")

type OutputsReadRow = {
	key: string, run: string, path: string, display_name: string, safe_note: string?, size_bytes: number,
	version: number, saved: { kind: "unsaved" } | { kind: "saved", label: string },
}
type OutputsRead = {
	revision: string, phase: "loading" | "denied" | "ready" | "cached", stale: boolean, page: number,
	has_more: boolean, selected_key: string?, items: { OutputsReadRow },
}

local function format_size(bytes: number): string
	if bytes < 1000 then
		return string.format("%d B", bytes)
	elseif bytes < 1000 * 1000 then
		return string.format("%.1f KB", bytes / 1000)
	end
	return string.format("%.1f MB", bytes / (1000 * 1000))
end

local function render_row(
	row: OutputsReadRow,
	view: OutputsRead,
	saves: destination.OutputsDestination?,
	compact: boolean
): heiko.Piece
	local title = ui.style(
		ui.button(
			row.display_name,
			{ kind = "outputs_read_select", key = row.key, revision = view.revision },
			"output-select-" .. row.key
		),
		{ selected = view.selected_key == row.key, variant = "ghost" }
	)
	local about = string.format("%s · %s · Run %s", row.path, format_size(row.size_bytes), row.run)
	if row.version > 1 then
		about ..= " · v" .. tostring(row.version)
	end
	local lines: { heiko.Piece } = { title, kit.caption(about) }
	local note = kit.non_empty(row.safe_note)
	if note then
		table.insert(lines, kit.caption(note))
	end

	local said: heiko.Piece? = nil
	local save: heiko.Piece? = nil
	if saves then
		said, save = destination.render_row(saves, row.key)
	end
	if said == nil and row.saved.kind == "saved" then
		said = kit.caption("Saved to " .. row.saved.label, "good")
	end
	if said then
		table.insert(lines, said)
	end

	local actions: { heiko.Piece } = {
		kit.button(
			"Open run",
			{ kind = "outputs_read_open_run", key = row.key, run = row.run, revision = view.revision },
			"output-open-" .. row.key,
			"ghost"
		),
	}
	if save then
		table.insert(actions, save)
	end
	if compact then
		table.insert(lines, kit.action_row(actions))
		return ui.style(ui.stack(lines), { surface = "table_row", spacing = "none" })
	end
	return ui.style(
		ui.row({ ui.style(ui.stack(lines), { spacing = "none", grow = true }), kit.action_row(actions) }),
		{ surface = "table_row", spacing = "normal", align = "center" }
	)
end

local function render(
	view: OutputsRead,
	window: heiko.Window,
	saves: destination.OutputsDestination?
): heiko.Piece
	local state_view = window.state.outputs_read
	local active_view: OutputsRead = if state_view ~= nil then state_view else view
	local compact = window.viewport.width < 720
	local badges: { heiko.Piece }? = if active_view.stale or active_view.phase == "cached"
		then { ui.badge("Offline · showing cached outputs", false) }
		else nil
	local header = kit.page_header({
		title = "Outputs",
		badges = badges,
		actions = if saves then { destination.render_place(saves, compact) } else nil,
		compact = compact,
	})

	if active_view.phase == "loading" then
		return ui.with_header(header, ui.text("Loading outputs…"))
	end
	if active_view.phase == "denied" then
		return ui.with_header(header, ui.style(ui.text("Outputs are unavailable for this workspace."), { tone = "neutral" }))
	end
	if #active_view.items == 0 then
		return ui.with_header(header, ui.style(ui.text("No run has handed over an output yet."), { tone = "neutral" }))
	end

	local body_items: { heiko.Piece } = {}
	local confirm = if saves then destination.render_confirm(saves, compact) else nil
	if confirm then
		table.insert(body_items, confirm)
	end
	for _, row in active_view.items do
		table.insert(body_items, render_row(row, active_view, saves, compact))
	end

	if active_view.page > 0 or active_view.has_more then
		local pager: { heiko.Piece } = {}
		if active_view.page > 0 then
			table.insert(
				pager,
				ui.button(
					"Previous",
					{ kind = "outputs_read_prev_page", revision = active_view.revision },
					"outputs-prev-page"
				)
			)
		end
		table.insert(pager, kit.caption(string.format("Page %d", active_view.page + 1)))
		if active_view.has_more then
			table.insert(
				pager,
				ui.button(
					"Next",
					{ kind = "outputs_read_next_page", revision = active_view.revision },
					"outputs-next-page"
				)
			)
		end
		table.insert(body_items, kit.action_row(pager))
	end

	return ui.with_header(header, kit.stack(body_items, "none"))
end

return table.freeze({ render = render })
