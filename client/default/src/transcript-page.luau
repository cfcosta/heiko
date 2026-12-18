--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")
local transcript_text = require("transcript-text")
local transcript_tools = require("transcript-tools")
local run_fork = require("run-fork")
local direnv_contributions = require("direnv-contributions")
local agent_panel = require("agent-panel")
local vcs_landed = require("vcs-landed")

local LIST_KEY = "run-transcript"
local ROW_HEIGHT = 56

local function find_tool_row(tools: any?, row_id: string): any?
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
	row: any,
	window: any,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local item = row.item
	local text_state = if window and window.state and window.state.transcript_text ~= nil
		then window.state.transcript_text
		else window.transcript_text
	local tools_state = if window and window.state and window.state.transcript_tools ~= nil
		then window.state.transcript_tools
		else window.transcript_tools
	local fork_state = if window and window.state and window.state.run_fork ~= nil
		then window.state.run_fork
		else window.run_fork

	if item.kind == "pending" then
		return ui.style(ui.text("Loading message…"), { text = "caption" })
	elseif item.kind == "user" then
		local text_row = transcript_text.find_row(text_state, row.id)
		if text_row ~= nil then
			return transcript_text.render_row(text_row, nav, children)
		end
		local label = if type(item.text) == "string" and #item.text > 0 then item.text else "Message"
		return ui.style(
			ui.button(label, { kind = "transcript_select", item = row.id }, "select"),
			{ selected = row.selected, accessible_name = label }
		)
	elseif item.kind == "assistant" then
		local text_row = transcript_text.find_row(text_state, row.id)
		if text_row ~= nil then
			return transcript_text.render_row(text_row, nav, children)
		end
		local label = if type(item.text) == "string" and #item.text > 0 then item.text else "Assistant"
		return ui.style(
			ui.button(label, { kind = "transcript_select", item = row.id }, "select"),
			{ selected = row.selected, accessible_name = label }
		)
	elseif item.kind == "tool" then
		local tool_row = find_tool_row(tools_state, row.id)
		if tool_row ~= nil then
			return transcript_tools.render_row(tool_row, nav, children, window)
		end
		local title = if type(item.subject) == "string" and #item.subject > 0
			then item.verb .. " " .. item.subject
			else item.verb
		local detail = if type(item.receipt) == "string" and #item.receipt > 0
			then item.status .. " · " .. item.receipt
			else item.status
		return ui.style(
			ui.stack({
				ui.style(
					ui.button(title, { kind = "transcript_select", item = row.id }, "select"),
					{ selected = row.selected, accessible_name = title }
				),
				ui.style(ui.text(detail), { text = "caption" }),
			}),
			{ spacing = "none" }
		)
	elseif item.kind == "notice" then
		local text_row = transcript_text.find_row(text_state, row.id)
		if text_row ~= nil then
			return transcript_text.render_row(text_row, nav, children)
		end
		local lines: { heiko.Piece } = {
			ui.style(ui.text(item.label), { text = "body", tone = if item.error then "bad" else "neutral" }),
		}
		if type(item.detail) == "string" and #item.detail > 0 then
			table.insert(lines, ui.style(ui.text(item.detail), { text = "caption" }))
		end
		return ui.style(ui.stack(lines), { spacing = "none" })
	elseif item.kind == "turn_end" then
		local checkpoint = run_fork.checkpoint_for_turn(fork_state, row.id, item.turn)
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
					{ kind = "transcript_fork", item = row.id, turn = item.turn },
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
		local text_row = transcript_text.find_row(text_state, row.id)
		if text_row ~= nil then
			return transcript_text.render_row(text_row, nav, children)
		end
		return ui.style(ui.text(item.plugin .. " · " .. item.key), { text = "caption" })
	else
		return ui.style(ui.text(item.label), { text = "caption" })
	end
end

local function render_run_header(page: any, chrome: any, compact: boolean): heiko.Piece?
	local slug = if chrome ~= nil and type(chrome.slug) == "string" and #chrome.slug > 0
		then chrome.slug
		elseif page ~= nil and type(page.run) == "string" and #page.run > 0
		then page.run
		else nil
	local title = if chrome ~= nil and type(chrome.title) == "string" and #chrome.title > 0
		then chrome.title
		else nil
	local parts: { heiko.Piece } = {}
	if slug ~= nil and slug ~= title then
		table.insert(parts, ui.badge(slug, false))
	end
	if title ~= nil then
		table.insert(parts, kit.display_title(title, compact))
	end
	if #parts == 0 then
		return nil
	end
	return ui.style(ui.stack(parts), { spacing = "small", align = "start" })
end

local function render(
	page_arg: any,
	window: any,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local state = if window ~= nil then window.state else nil
	local page = if page_arg ~= nil
		then page_arg
		elseif state ~= nil and state.transcript_page ~= nil
		then state.transcript_page
		else nil
	if page == nil then
		return ui.style(ui.text("No messages yet."), { text = "caption" })
	end

	local compact = window ~= nil and window.viewport ~= nil and window.viewport.width < 720
	local chrome = if state ~= nil and state.run_chrome ~= nil
		then state.run_chrome
		else window.run_chrome
	local text_state = if state ~= nil and state.transcript_text ~= nil
		then state.transcript_text
		else window.transcript_text
	local tools_state = if state ~= nil and state.transcript_tools ~= nil
		then state.transcript_tools
		else window.transcript_tools
	local run_header = render_run_header(page, chrome, compact)

	local content: heiko.Piece
	if page.count == 0 then
		local empty_items: { heiko.Piece } = {}
		if run_header ~= nil then
			table.insert(empty_items, run_header)
		end
		table.insert(empty_items, ui.style(ui.text("No messages yet."), { text = "caption" }))
		content = ui.style(ui.stack(empty_items), { spacing = "large", max_width = 760 })
	elseif page.count <= 64 and (text_state ~= nil or tools_state ~= nil) then
		local row_items: { heiko.Piece } = {}
		for index = 0, page.count - 1 do
			local entry = page.rows[index - page.start + 1]
			if entry ~= nil then
				table.insert(row_items, render_row(entry, window, nav, children))
			else
				table.insert(row_items, ui.style(ui.text("Loading message…"), { text = "caption" }))
			end
		end
		if run_header ~= nil then
			content = ui.style(
				ui.stack({
					run_header,
					ui.style(ui.stack(row_items), { spacing = "normal" }),
				}),
				{ spacing = "large", max_width = 760 }
			)
		else
			content = ui.style(ui.stack(row_items), { spacing = "normal", max_width = 760 })
		end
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
			ui.button("Jump to latest", { kind = "transcript_jump_to_latest" }, "transcript-jump-latest")
		)
	end
	local context = transcript_text.render_context(text_state, children)
	if context ~= nil then
		content = ui.with_header(context, content)
	end
	if state ~= nil and state.agent_panel ~= nil and #state.agent_panel.latest_events > 0 then
		content = ui.with_header(agent_panel.render_events(state.agent_panel, window), content)
	end
	local vcs_landed_view: any = (state and state.vcs_landed) or window.vcs_landed
	if vcs_landed_view ~= nil and #vcs_landed_view.landings > 0 then
		content = ui.with_header(vcs_landed.render(vcs_landed_view, window, nav, children), content)
	end
	if #status_items > 0 then
		content = ui.with_header(ui.style(ui.row(status_items), { spacing = "small" }), content)
	end

	local footer_parts: { heiko.Piece } = {}
	if state ~= nil and state.direnv_contributions ~= nil then
		local direnv_composer = direnv_contributions.render_composer(state.direnv_contributions, nav, children)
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
