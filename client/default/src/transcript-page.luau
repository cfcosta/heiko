--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local transcript_text = require("./transcript-text")
local transcript_tools = require("./transcript-tools")
local direnv_contributions = require("./direnv-contributions")
local agent_panel = require("./agent-panel")

local LIST_KEY = "run-transcript"
local ROW_HEIGHT = 56

local function index_rows(rows: { [string]: any }, view: any?)
	if view then
		for _, row in view.rows do
			rows[row.id] = row
		end
	end
end

local function render_row(
	row: any,
	detail: any?,
	window: any,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local item = row.item
	if item.kind == "pending" then
		return kit.caption("Loading message…")
	elseif item.kind == "events" then
		return agent_panel.render_event_card(item)
	elseif detail ~= nil then
		if item.kind == "tool" then
			return transcript_tools.render_row(detail, nav, children, window)
		end
		return transcript_text.render_row(detail, nav, children)
	elseif item.kind == "user" or item.kind == "assistant" then
		local fallback = if item.kind == "user" then "Message" else "Assistant"
		local label = if type(item.text) == "string" and #item.text > 0 then item.text else fallback
		return ui.style(
			ui.button(label, { kind = "transcript_select", item = row.id }, "select"),
			{ selected = row.selected, accessible_name = label }
		)
	elseif item.kind == "tool" then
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
				kit.caption(detail),
			}),
			{ spacing = "none" }
		)
	elseif item.kind == "notice" then
		local lines: { heiko.Piece } = {
			kit.body(item.label, if item.error then "bad" else "neutral"),
		}
		if type(item.detail) == "string" and #item.detail > 0 then
			table.insert(lines, kit.caption(item.detail))
		end
		return kit.stack(lines, "none")
	elseif item.kind == "turn_end" then
		return kit.caption("Turn " .. tostring(item.turn) .. " ended")
	elseif item.kind == "pictures" then
		return kit.caption(string.format("%d image attachment(s)", item.count))
	elseif item.kind == "anchor" then
		return kit.caption(item.plugin .. " · " .. item.key)
	else
		return kit.caption(item.label)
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
	page: any,
	window: any,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local state = window.state
	local compact = window.viewport.width < 720
	local chrome = state.run_chrome
	local text_state = state.transcript_text
	local tools_state = state.transcript_tools
	local details: { [string]: any } = {}
	index_rows(details, text_state)
	index_rows(details, tools_state)
	local run_header = render_run_header(page, chrome, compact)

	local content: heiko.Piece
	if page.count == 0 then
		local empty_items: { heiko.Piece } = {}
		if run_header ~= nil then
			table.insert(empty_items, run_header)
		end
		table.insert(empty_items, kit.caption("No messages yet."))
		content = ui.style(ui.stack(empty_items), { spacing = "large", max_width = 760 })
	elseif page.count <= 64 and (text_state ~= nil or tools_state ~= nil) then
		local row_items: { heiko.Piece } = {}
		for index = 0, page.count - 1 do
			local entry = page.rows[index - page.start + 1]
			if entry ~= nil then
				table.insert(row_items, render_row(entry, details[entry.id], window, nav, children))
			else
				table.insert(row_items, kit.caption("Loading message…"))
			end
		end
		if run_header ~= nil then
			content = ui.style(
				ui.stack({
					run_header,
					kit.stack(row_items, "normal"),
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
						table.insert(rows, { id = entry.id, content = render_row(entry, details[entry.id], window, nav, no_mounts) })
					else
						table.insert(rows, {
							id = "pending:" .. page.run .. ":" .. tostring(index),
							content = kit.caption("Loading message…"),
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
	if #status_items > 0 then
		content = ui.with_header(kit.row(status_items, "small"), content)
	end

	local footer_parts: { heiko.Piece } = {}
	if state.direnv_contributions ~= nil then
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
		content = ui.with_footer(content, kit.stack(footer_parts, "small"))
	end
	return content
end

return table.freeze({ render = render })
