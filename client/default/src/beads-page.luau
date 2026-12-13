--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function format_bytes(bytes: number): string
	if bytes < 1024 then
		return string.format("%d B", bytes)
	end
	return string.format("%.1f KiB", bytes / 1024)
end

local function render_export(page: heiko.BeadsPage, nav: heiko.Navigation): heiko.Piece
	local items: { heiko.Piece } = {
		ui.style(ui.text("Export"), { text = "heading" }),
	}

	if page.export.kind == "unavailable" then
		table.insert(items, ui.style(ui.text(page.export.reason), { text = "caption" }))
	elseif page.export.kind == "partial_graph_only" then
		local noun = if page.export.count == 1 then "issue" else "issues"
		table.insert(
			items,
			ui.style(
				ui.row({
					ui.badge("Partial graph only", false),
					ui.style(
						ui.text(string.format("%d %s in local graph projection", page.export.count, noun)),
						{ text = "caption" }
					),
				}),
				{ spacing = "small", align = "center" }
			)
		)
		table.insert(
			items,
			ui.style(
				ui.text(
					"Partial graph-only projection — not a full Beads backup. Connect to your computer to export complete JSONL."
				),
				{ text = "caption", tone = "info" }
			)
		)
	else
		local noun = if page.export.issue_count == 1 then "issue" else "issues"
		local meta_row: { heiko.Piece } = {
			ui.badge(string.format("%d %s", page.export.issue_count, noun), false),
			ui.style(ui.text(format_bytes(page.export.byte_len)), { text = "caption" }),
		}
		if page.export.truncated then
			table.insert(meta_row, ui.badge("Truncated", false))
		end
		table.insert(items, ui.style(ui.row(meta_row), { spacing = "small", align = "center" }))

		if page.export.truncated then
			table.insert(
				items,
				ui.style(
					ui.text(
						string.format(
							"Export truncated at 512 KiB (%s total). Full JSONL exceeds the display limit.",
							format_bytes(page.export.byte_len)
						)
					),
					{ text = "caption", tone = "bad" }
				)
			)
		end

		if page.export.jsonl == "" then
			table.insert(items, ui.style(ui.text("No issues to export in this project."), { text = "caption" }))
		else
			local preview = page.export.jsonl
			if #preview > 1024 then
				preview = string.sub(preview, 1, 1024) .. "\n…"
			end
			table.insert(items, ui.style(ui.text(preview), { text = "body" }))
		end
	end

	if page.can_export and not page.offline then
		table.insert(
			items,
			ui.button(
				"Refresh export",
				nav.beads_page({ kind = "refresh_export", project = page.project, revision = page.revision }),
				"beads-refresh-export"
			)
		)
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render_import(
	page: heiko.BeadsPage,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local items: { heiko.Piece } = {
		ui.style(ui.text("Import"), { text = "heading" }),
	}

	if page.project ~= "" then
		table.insert(
			items,
			ui.style(
				ui.text("Target project: " .. page.project_label .. " (" .. page.project .. ")"),
				{ text = "caption" }
			)
		)
	end

	if page.offline then
		table.insert(
			items,
			ui.style(ui.text("Offline: connect to your computer to import Beads JSONL."), { text = "caption" })
		)
		return ui.style(ui.stack(items), { spacing = "small" })
	end

	if not page.can_import then
		table.insert(
			items,
			ui.style(ui.text("Import is unavailable for this project."), { text = "caption" })
		)
		return ui.style(ui.stack(items), { spacing = "small" })
	end

	local input_slot = children[page.import_input_slot]
	if input_slot then
		table.insert(items, input_slot)
	end

	local phase = page.import_phase
	if phase.kind == "confirming" then
		local line_noun = if phase.line_count == 1 then "line" else "lines"
		table.insert(
			items,
			ui.style(
				ui.text(
					string.format(
						"Import %d %s into project %s?",
						phase.line_count,
						line_noun,
						phase.target_project
					)
				),
				{ tone = "info" }
			)
		)
		table.insert(
			items,
			ui.style(
				ui.row({
					ui.button(
						"Confirm import",
						nav.beads_page({
							kind = "confirm_import",
							project = page.project,
							revision = page.revision,
						}),
						"beads-confirm-import"
					),
					ui.button(
						"Cancel",
						nav.beads_page({
							kind = "cancel_import",
							project = page.project,
							revision = page.revision,
						}),
						"beads-cancel-import"
					),
				}),
				{ spacing = "small", align = "center" }
			)
		)
	elseif phase.kind == "submitting" then
		table.insert(
			items,
			ui.style(ui.text("Importing into " .. page.project_label .. "…"), { text = "caption", tone = "info" })
		)
	else
		if phase.kind == "succeeded" then
			table.insert(items, ui.style(ui.text(phase.summary), { text = "caption", tone = "good" }))
		elseif phase.kind == "failed" then
			table.insert(items, ui.style(ui.text(phase.message), { tone = "bad" }))
		end
		table.insert(
			items,
			ui.button(
				"Import JSONL",
				nav.beads_page({
					kind = "request_import",
					project = page.project,
					revision = page.revision,
				}),
				"beads-request-import"
			)
		)
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render(
	page: heiko.BeadsPage,
	_window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local title_items: { heiko.Piece } = {
		ui.style(ui.text("Beads"), { text = "heading" }),
	}
	if page.project_label ~= "" then
		table.insert(title_items, ui.badge(page.project_label, false))
	end
	if page.offline then
		table.insert(title_items, ui.badge("Offline", false))
	end

	local header = ui.style(ui.row(title_items), { spacing = "small", align = "center" })
	local body = ui.style(
		ui.stack({
			render_export(page, nav),
			render_import(page, nav, children),
		}),
		{ spacing = "normal" }
	)

	return ui.with_header(header, body)
end

return table.freeze({ render = render })
