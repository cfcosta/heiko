--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local function dispatch(payload: { [string]: any }): heiko.Action
	return payload :: any
end

local function non_empty(value: any): boolean
	return type(value) == "string" and #value > 0
end

local function format_bytes(bytes: number): string
	if bytes < 1024 then
		return string.format("%d B", bytes)
	end
	return string.format("%.1f KiB", bytes / 1024)
end

local function render_export(page: any): heiko.Piece
	local items: { heiko.Piece } = { kit.heading("Export") }

	if page.export.kind == "unavailable" then
		table.insert(items, kit.caption(page.export.reason))
	elseif page.export.kind == "partial_graph_only" then
		local count: number = page.export.count
		local noun: string = if count == 1 then "issue" else "issues"
		table.insert(items, kit.action_row({
			ui.badge("Partial graph only", false),
			kit.caption(string.format("%d %s in local graph projection", count, noun)),
		}))
		table.insert(
			items,
			kit.caption(
				"Partial graph-only projection — not a full Beads backup. Connect to your computer to export complete JSONL.",
				"info"
			)
		)
	else
		local issue_count: number = page.export.issue_count
		local noun: string = if issue_count == 1 then "issue" else "issues"
		local meta_row: { heiko.Piece } = {
			ui.badge(string.format("%d %s", issue_count, noun), false),
			kit.caption(format_bytes(page.export.byte_len)),
		}
		if page.export.truncated then
			table.insert(meta_row, ui.badge("Truncated", false))
		end
		table.insert(items, kit.action_row(meta_row))

		if page.export.truncated then
			table.insert(
				items,
				kit.caption(
					string.format(
						"Export truncated at 512 KiB (%s total). Full JSONL exceeds the display limit.",
						format_bytes(page.export.byte_len)
					),
					"bad"
				)
			)
		end

		if not non_empty(page.export.jsonl) then
			table.insert(items, kit.empty_state("No issues to export in this project."))
		else
			local preview = page.export.jsonl
			if #preview > 1024 then
				preview = string.sub(preview, 1, 1024) .. "\n…"
			end
			table.insert(items, kit.body(preview))
		end
	end

	if page.can_export and not page.offline then
		table.insert(
			items,
			ui.button(
				"Refresh export",
				dispatch({ kind = "beads_refresh_export", project = page.project, revision = page.revision }),
				"beads-refresh-export"
			)
		)
	end

	return kit.stack(items, "small")
end

local function render_import(page: any, children: heiko.RootChildren): heiko.Piece
	local items: { heiko.Piece } = { kit.heading("Import") }

	if non_empty(page.project) then
		table.insert(items, kit.caption("Target project: " .. page.project_label .. " (" .. page.project .. ")"))
	end

	if page.offline then
		table.insert(items, kit.caption("Offline: connect to your computer to import Beads JSONL."))
		return kit.stack(items, "small")
	end

	if not page.can_import then
		table.insert(items, kit.caption("Import is unavailable for this project."))
		return kit.stack(items, "small")
	end

	local input_slot = children[page.import_input_slot]
	if input_slot then
		table.insert(items, input_slot)
	end

	local phase = page.import_phase
	if phase.kind == "confirming" then
		local line_count: number = phase.line_count
		local target_project: string = phase.target_project
		local line_noun: string = if line_count == 1 then "line" else "lines"
		table.insert(items, kit.confirm_row({
			prompt = string.format("Import %d %s into project %s?", line_count, line_noun, target_project),
			prompt_tone = "info",
			confirm_label = "Confirm import",
			on_confirm = dispatch({ kind = "beads_confirm_import", project = page.project }),
			confirm_key = "beads-confirm-import",
			cancel_label = "Cancel",
			on_cancel = dispatch({ kind = "beads_cancel_import", project = page.project }),
			cancel_key = "beads-cancel-import",
		}))
	elseif phase.kind == "submitting" then
		table.insert(items, kit.caption("Importing into " .. page.project_label .. "…", "info"))
	else
		if phase.kind == "succeeded" then
			table.insert(items, kit.caption(phase.summary, "good"))
		elseif phase.kind == "failed" then
			table.insert(items, ui.style(ui.text(phase.message), { tone = "bad" }))
		end
		table.insert(
			items,
			ui.button(
				"Import JSONL",
				dispatch({ kind = "beads_request_import", project = page.project }),
				"beads-request-import"
			)
		)
	end

	return kit.stack(items, "small")
end

local function render(
	legacy_page: any,
	window: heiko.Window,
	_nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local state: any = (window :: any).state
	local page: any = if state ~= nil and state.beads_page ~= nil then state.beads_page else legacy_page
	local badges: { heiko.Piece } = {}
	if non_empty(page.project_label) then
		table.insert(badges, ui.badge(page.project_label, false))
	end
	if page.offline then
		table.insert(badges, ui.badge("Offline", false))
	end

	local header = kit.page_header({ title = "Beads", badges = badges })
	local body = kit.stack({
		render_export(page),
		render_import(page, children),
	}, "normal")

	return ui.with_header(header, body)
end

return table.freeze({ render = render })
