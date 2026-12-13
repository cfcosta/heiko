--!strict

local heiko = require("heiko")
local ui = heiko.ui

local LIST_KEY = "run-transcript"
local ROW_HEIGHT = 56

local function render_row(row: heiko.TranscriptRow, nav: heiko.Navigation): heiko.Piece
	local item = row.item
	if item.kind == "pending" then
		return ui.style(ui.text("Loading message…"), { text = "caption" })
	elseif item.kind == "user" then
		local label = if item.text ~= "" then item.text else "Message"
		return ui.style(
			ui.button(label, nav.transcript_page({ kind = "select", item = row.id }), "select"),
			{ selected = row.selected, accessible_name = label }
		)
	elseif item.kind == "assistant" then
		local label = if item.text ~= "" then item.text else "Assistant"
		return ui.style(
			ui.button(label, nav.transcript_page({ kind = "select", item = row.id }), "select"),
			{ selected = row.selected, accessible_name = label }
		)
	elseif item.kind == "tool" then
		local title = if item.subject ~= "" then item.verb .. " " .. item.subject else item.verb
		local detail = if item.receipt ~= "" then item.status .. " · " .. item.receipt else item.status
		return ui.style(
			ui.stack({
				ui.style(
					ui.button(title, nav.transcript_page({ kind = "select", item = row.id }), "select"),
					{ selected = row.selected, accessible_name = title }
				),
				ui.style(ui.text(detail), { text = "caption" }),
			}),
			{ spacing = "none" }
		)
	elseif item.kind == "notice" then
		local lines: { heiko.Piece } = {
			ui.style(ui.text(item.label), { text = "body", tone = if item.error then "bad" else "neutral" }),
		}
		if item.detail ~= nil and item.detail ~= "" then
			table.insert(lines, ui.style(ui.text(item.detail), { text = "caption" }))
		end
		return ui.style(ui.stack(lines), { spacing = "none" })
	elseif item.kind == "turn_end" then
		local parts: { heiko.Piece } = {
			ui.style(ui.text("Turn " .. tostring(item.turn) .. " ended"), { text = "caption" }),
		}
		if item.can_fork then
			table.insert(
				parts,
				ui.button(
					item.fork_label,
					nav.transcript_page({ kind = "fork", item = row.id, turn = item.turn }),
					"btn-fork"
				)
			)
		else
			table.insert(parts, ui.style(ui.text(item.fork_label), { text = "caption" }))
		end
		return ui.style(ui.row(parts), { spacing = "small" })
	elseif item.kind == "pictures" then
		return ui.style(ui.text(string.format("%d image attachment(s)", item.count)), { text = "caption" })
	elseif item.kind == "anchor" then
		return ui.style(ui.text(item.plugin .. " · " .. item.key), { text = "caption" })
	else
		return ui.style(ui.text(item.label), { text = "caption" })
	end
end

local function render(
	page: heiko.TranscriptPage,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local content: heiko.Piece
	if page.count == 0 then
		content = ui.style(ui.text("No messages yet."), { text = "caption" })
	else
		local source: heiko.VirtualSource = {
			key = LIST_KEY,
			count = page.count,
			revision = page.revision,
			row_height = ROW_HEIGHT,
			locate = function(_)
				return page.anchor_index
			end,
			read_rows = function(start, length)
				local rows: { heiko.VirtualRow } = {}
				for index = start, start + length - 1 do
					local entry = page.rows[index - page.start + 1]
					if entry ~= nil then
						table.insert(rows, { id = entry.id, content = render_row(entry, nav) })
					else
						table.insert(rows, {
							id = "pending:" .. page.run .. ":" .. tostring(index),
							content = ui.style(ui.text("Loading message…"), { text = "caption" }),
						})
					end
				end
				return { revision = page.revision, rows = rows }
			end,
		}
		local viewport = window.virtual_lists[LIST_KEY]
		if viewport == nil and page.follow_tail and page.count > 0 then
			viewport = {
				start = math.max(0, page.count - 24),
				end_exclusive = page.count,
				revision = page.revision,
			}
		end
		content = ui.virtual_list(source, viewport)
	end

	local status_items: { heiko.Piece } = {}
	if not page.complete then
		table.insert(
			status_items,
			ui.style(
				ui.text(string.format("Incomplete history (%d missing)", page.missing_count)),
				{ text = "caption", tone = "warn" }
			)
		)
	end
	if not page.follow_tail and page.count > 0 then
		table.insert(
			status_items,
			ui.button("Jump to latest", nav.transcript_page({ kind = "jump_to_latest" }), "transcript-jump-latest")
		)
	end
	content = ui.with_header(ui.style(ui.row(status_items), { spacing = "small" }), content)

	local footer = children["native/run-footer"]
	if footer ~= nil then
		content = ui.with_footer(content, footer)
	end
	return content
end

return table.freeze({ render = render })
