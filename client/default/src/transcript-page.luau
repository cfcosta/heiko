--!strict

local heiko = require("heiko")
local ui = heiko.ui
local transcript_text = require("transcript-text")
local transcript_tools = require("transcript-tools")
local run_fork = require("run-fork")
local direnv_contributions = require("direnv-contributions")
local agent_panel = require("agent-panel")
local vcs_landed = require("vcs-landed")

local LIST_KEY = "run-transcript"
local ROW_HEIGHT = 56

local function find_tool_row(tools: heiko.TranscriptTools?, row_id: string): heiko.ToolStepRow?
	if tools == nil then
		return nil
	end
	for _, row in tools.rows do
		if row.id == row_id then
			return row
		end
	end
	return nil
end

local function render_row(
	row: heiko.TranscriptRow,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local item = row.item
	if item.kind == "pending" then
		return ui.style(ui.text("Loading message…"), { text = "caption" })
	elseif item.kind == "user" then
		local text_row = transcript_text.find_row(window.transcript_text, row.id)
		if text_row ~= nil then
			return transcript_text.render_row(text_row, nav, children)
		end
		local label = if item.text ~= "" then item.text else "Message"
		return ui.style(
			ui.button(label, nav.transcript_page({ kind = "select", item = row.id }), "select"),
			{ selected = row.selected, accessible_name = label }
		)
	elseif item.kind == "assistant" then
		local text_row = transcript_text.find_row(window.transcript_text, row.id)
		if text_row ~= nil then
			return transcript_text.render_row(text_row, nav, children)
		end
		local label = if item.text ~= "" then item.text else "Assistant"
		return ui.style(
			ui.button(label, nav.transcript_page({ kind = "select", item = row.id }), "select"),
			{ selected = row.selected, accessible_name = label }
		)
	elseif item.kind == "tool" then
		local tool_row = find_tool_row(window.transcript_tools, row.id)
		if tool_row ~= nil then
			return transcript_tools.render_row(tool_row, nav, children, window)
		end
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
		local text_row = transcript_text.find_row(window.transcript_text, row.id)
		if text_row ~= nil then
			return transcript_text.render_row(text_row, nav, children)
		end
		local lines: { heiko.Piece } = {
			ui.style(ui.text(item.label), { text = "body", tone = if item.error then "bad" else "neutral" }),
		}
		if item.detail ~= nil and item.detail ~= "" then
			table.insert(lines, ui.style(ui.text(item.detail), { text = "caption" }))
		end
		return ui.style(ui.stack(lines), { spacing = "none" })
	elseif item.kind == "turn_end" then
		local checkpoint = run_fork.checkpoint_for_turn(window.run_fork, row.id, item.turn)
		if checkpoint ~= nil then
			return run_fork.render_checkpoint(checkpoint, nav)
		end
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
		local text_row = transcript_text.find_row(window.transcript_text, row.id)
		if text_row ~= nil then
			return transcript_text.render_row(text_row, nav, children)
		end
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
	elseif page.count <= 64 and (window.transcript_text ~= nil or window.transcript_tools ~= nil) then
		local items: { heiko.Piece } = {}
		for index = 0, page.count - 1 do
			local entry = page.rows[index - page.start + 1]
			if entry ~= nil then
				table.insert(items, render_row(entry, window, nav, children))
			else
				table.insert(items, ui.style(ui.text("Loading message…"), { text = "caption" }))
			end
		end
		content = ui.style(ui.stack(items), { spacing = "small" })
	else
		local no_mounts: heiko.RootChildren = {}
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
						table.insert(rows, { id = entry.id, content = render_row(entry, window, nav, no_mounts) })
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
	local context = transcript_text.render_context(window.transcript_text, children)
	if context ~= nil then
		content = ui.with_header(context, content)
	end
	if window.agent_panel ~= nil and #window.agent_panel.latest_events > 0 then
		content = ui.with_header(agent_panel.render_events(window.agent_panel, window), content)
	end
	if window.vcs_landed ~= nil and #window.vcs_landed.landings > 0 then
		content = ui.with_header(vcs_landed.render(window.vcs_landed, window, nav, children), content)
	end
	content = ui.with_header(ui.style(ui.row(status_items), { spacing = "small" }), content)

	local footer_parts: { heiko.Piece } = {}
	if window.direnv_contributions ~= nil then
		local direnv_composer = direnv_contributions.render_composer(window.direnv_contributions, nav, children)
		if direnv_composer ~= nil then
			table.insert(footer_parts, direnv_composer)
		end
	end
	local footer = children["native/run-footer"]
	if footer ~= nil then
		table.insert(footer_parts, footer)
	end
	if #footer_parts == 1 then
		content = ui.with_footer(content, footer_parts[1])
	elseif #footer_parts > 1 then
		content = ui.with_footer(content, ui.style(ui.stack(footer_parts), { spacing = "small" }))
	end
	return content
end

return table.freeze({ render = render })
