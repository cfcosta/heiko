--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local header = require("./run-header")
local transcript_tools = require("./transcript-tools")
local direnv_contributions = require("./direnv-contributions")
local agent_panel = require("./agent-panel")

local LIST_KEY = "run-transcript"
local ROW_HEIGHT = 56

type Item = agent_panel.EventCard | transcript_tools.ToolRow
	| { kind: "notice", label: string, detail: string?, error: boolean, retry: boolean }
	| { kind: "user" | "assistant", text: string, slot: string?, about: { string }? }
	| { kind: "duplicate_tool", verb: string, subject: string, receipt: string, status: string }
	| { kind: "turn_end", turn: number }
	| { kind: "pictures", count: number }
	| { kind: "anchor", source_label: string, key: string, slot: string? }
	| { kind: "other", label: string }
type Row = { id: string, selected: boolean, item: Item }
export type Page = {
	run: string, revision: string, count: number, start: number, follow_tail: boolean, rows: { Row },
	inline: boolean, context_slot: string?,
}

local function render_row(
	row: Row,
	window: heiko.Window,
	nav: heiko.Navigation,
	mounts: heiko.RootChildren?
): heiko.Piece
	local item = row.item
	if item.kind == "events" then
		return agent_panel.render_event_card(item)
	elseif item.kind == "tool" then
		return transcript_tools.render_row(item, nav, mounts or {}, window)
	elseif item.kind == "user" or item.kind == "assistant" then
		if mounts and item.slot then return mounts[item.slot] end
		local fallback = if item.kind == "user" then "Message" else "Assistant"
		local label = kit.non_empty(item.text) or fallback
		if mounts and item.kind == "user" then
			local said: { heiko.Piece } = { ui.prose(label) }
			local about: { heiko.Piece } = {}
			for _, name in item.about or {} do
				table.insert(about, ui.badge(name))
			end
			if #about > 0 then table.insert(said, 1, kit.row(about, "small")) end
			return ui.style({
				piece = "row",
				key = "transcript-user-" .. row.id,
				children = {
					ui.style(ui.badge("C"), { tone = "info" }),
					ui.style(ui.stack(said), { surface = "card", grow = true }),
				},
			}, { spacing = "small", align = "start" })
		end
		return ui.style(
			ui.button(label, { kind = "transcript_select", item = row.id }, "select"),
			{ selected = row.selected, accessible_name = label }
		)
	elseif item.kind == "duplicate_tool" then
		local title = if type(item.subject) == "string" and #item.subject > 0
			then item.verb .. " " .. item.subject
			else item.verb
		local receipt = if type(item.receipt) == "string" and #item.receipt > 0
			then item.status .. " · " .. item.receipt
			else item.status
		return ui.style(
			ui.stack({
				ui.style(
					ui.button(title, { kind = "transcript_select", item = row.id }, "select-" .. row.id),
					{ selected = row.selected, accessible_name = title }
				),
				kit.caption(receipt),
			}),
			{ spacing = "none" }
		)
	elseif item.kind == "notice" then
		local lines: { heiko.Piece } = {
			kit.body(item.label, if item.error then "bad" elseif item.retry then "warn" else "neutral"),
		}
		if type(item.detail) == "string" and #item.detail > 0 then
			table.insert(lines, kit.caption(item.detail))
		end
		return { piece = "stack", key = "transcript-notice-" .. row.id, children = lines }
	elseif item.kind == "turn_end" then
		return kit.caption("Turn " .. tostring(item.turn) .. " ended")
	elseif item.kind == "pictures" then
		local label = if item.count == 1
			then "1 image attachment"
			else string.format("%d image attachments", item.count)
		return ui.style(
			ui.row({ ui.style(ui.badge(label), { tone = "neutral" }) }),
			{ align = "center", spacing = "small" }
		)
	elseif item.kind == "anchor" then
		if mounts and item.slot then return mounts[item.slot] end
		return kit.caption(item.source_label .. " · " .. item.key)
	else
		return kit.caption(item.label)
	end
end

local function render_run_header(_page: Page, chrome: header.Chrome?, compact: boolean): heiko.Piece?
	local title: string? = if chrome and chrome.kind == "ready" then kit.non_empty(chrome.title) else nil
	if title == nil then
		return nil
	end
	return kit.display_title(title, compact)
end

local function render(page: Page, window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local state = window.state
	local compact = window.viewport.width < 720
	local chrome = state.run_chrome
	local run_header = render_run_header(page, chrome, compact)

	local content: heiko.Piece
	if page.count == 0 then
		local empty_items: { heiko.Piece } = {}
		if run_header ~= nil then
			table.insert(empty_items, run_header)
		end
		table.insert(empty_items, kit.caption("No messages yet."))
		content = ui.style(ui.stack(empty_items), { spacing = "large", max_width = 760 })
	elseif page.inline then
		local row_items: { heiko.Piece } = {}
		for _, entry in page.rows do
			table.insert(row_items, render_row(entry, window, nav, children))
		end
		if run_header ~= nil then
			content = ui.style(
				{
					piece = "stack",
					key = "transcript-inline-" .. page.run,
					children = {
						run_header,
						kit.stack(row_items, "normal"),
					},
				},
				{ spacing = "large", max_width = 760, stick_bottom = page.follow_tail }
			)
		else
			content = ui.style(
				{
					piece = "stack",
					key = "transcript-inline-" .. page.run,
					children = row_items,
				},
				{ spacing = "normal", max_width = 760, stick_bottom = page.follow_tail }
			)
		end
	else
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
		content = kit.virtual_list({
			key = LIST_KEY, count = page.count, revision = page.revision, row_height = ROW_HEIGHT,
			rows = page.rows, start = page.start, viewport = viewport, id = kit.row_id,
			render_row = function(entry: Row) return render_row(entry, window, nav, nil) end,
		})
	end

	local context = if page.context_slot then children[page.context_slot] else nil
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
