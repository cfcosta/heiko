--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local header = require("./run-header")
local transcript_text = require("./transcript-text")
local transcript_tools = require("./transcript-tools")
local direnv_contributions = require("./direnv-contributions")
local agent_panel = require("./agent-panel")

local LIST_KEY = "run-transcript"
local ROW_HEIGHT = 56

type Notice = { kind: "notice", label: string, detail: string?, error: boolean }
type Item = agent_panel.EventCard | Notice
	| { kind: "user" | "assistant", text: string }
	| { kind: "tool", verb: string, subject: string, receipt: string, status: string }
	| { kind: "turn_end", turn: number }
	| { kind: "pictures", count: number }
	| { kind: "anchor", plugin: string, key: string }
	| { kind: "other", label: string }
type Row = { id: string, selected: boolean, item: Item }
export type Page = { run: string, revision: string, count: number, start: number, follow_tail: boolean, rows: { Row } }
type TextRow = {
	id: string,
	kind: Notice | { kind: "user", text: string, mount_slot: string? } | { kind: "assistant", rich_slot: string }
		| { kind: "anchor", plugin: string, key: string, source_label: string, mount_slot: string },
}
type Details = { text: { [string]: TextRow }, tools: { [string]: transcript_tools.ToolRow } }

local function render_row(
	row: Row,
	details: Details,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local item = row.item
	if item.kind == "events" then
		return agent_panel.render_event_card(item)
	elseif item.kind == "tool" and details.tools[row.id] then
		return transcript_tools.render_row(details.tools[row.id], nav, children, window)
	elseif details.text[row.id] then
		return transcript_text.render_row(details.text[row.id], nav, children)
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
		local receipt = if type(item.receipt) == "string" and #item.receipt > 0
			then item.status .. " · " .. item.receipt
			else item.status
		return ui.style(
			ui.stack({
				ui.style(
					ui.button(title, { kind = "transcript_select", item = row.id }, "select"),
					{ selected = row.selected, accessible_name = title }
				),
				kit.caption(receipt),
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

local function render_run_header(page: Page, chrome: header.Chrome?, compact: boolean): heiko.Piece?
	local slug = kit.non_empty(page.run)
	local title: string? = if chrome and chrome.kind == "ready" then kit.non_empty(chrome.title) else nil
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

local function render(page: Page, window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local state = window.state
	local compact = window.viewport.width < 720
	local chrome = state.run_chrome
	local text_state: { rows: { TextRow }, has_context: boolean, context_slot: string? }? = state.transcript_text
	local tools_state: { rows: { transcript_tools.ToolRow } }? = state.transcript_tools
	local details: Details = { text = {}, tools = {} }
	if text_state then
		for _, row in text_state.rows do details.text[row.id] = row end
	end
	if tools_state then
		for _, row in tools_state.rows do details.tools[row.id] = row end
	end
	local run_header = render_run_header(page, chrome, compact)

	local content: heiko.Piece
	if page.count == 0 then
		local empty_items: { heiko.Piece } = {}
		if run_header ~= nil then
			table.insert(empty_items, run_header)
		end
		table.insert(empty_items, kit.caption("No messages yet."))
		content = ui.style(ui.stack(empty_items), { spacing = "large", max_width = 760 })
	elseif text_state ~= nil then
		local row_items: { heiko.Piece } = {}
		for _, entry in page.rows do
			table.insert(row_items, render_row(entry, details, window, nav, children))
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
				return nil
			end,
			read_rows = function(start, length)
				local rows: { heiko.VirtualRow } = {}
				for index = start, start + length - 1 do
					local entry = page.rows[index - page.start + 1]
					table.insert(
						rows,
						{ id = entry.id, content = render_row(entry, details, window, nav, no_mounts) }
					)
				end
				return { revision = page.revision, rows = rows }
			end,
		}
		local viewport: heiko.VirtualViewport? = window.virtual_lists[LIST_KEY]
		if page.follow_tail then
			local tail: heiko.VirtualViewport = {
				start = math.max(
					0,
					page.count - (if viewport then math.max(24, viewport.end_exclusive - viewport.start) else 24)
				),
				end_exclusive = page.count,
				revision = page.revision,
			}
			viewport = tail
		end
		content = ui.virtual_list(source, viewport)
	end

	local context = transcript_text.render_context(text_state, children)
	if context ~= nil then
		content = ui.with_header(context, content)
	end
	local footer_parts: { heiko.Piece } = {}
	if not page.follow_tail then
		table.insert(
			footer_parts,
			ui.button("Jump to latest", { kind = "transcript_jump_to_latest" }, "transcript-jump-latest")
		)
	end
	local direnv: heiko.DirenvContributions? = state.direnv_contributions
	if direnv then
		local direnv_composer = direnv_contributions.render_composer(direnv, nav, children)
		if direnv_composer ~= nil then
			table.insert(footer_parts, direnv_composer)
		end
	end
	local footer = children.composer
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
