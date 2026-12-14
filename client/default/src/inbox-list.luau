--!strict

local heiko = require("heiko")
local ui = heiko.ui
local direnv_contributions = require("direnv-contributions")
local agents_notices = require("agents-notices")
local mcp_contributions = require("mcp-contributions")
local codemode_decisions = require("codemode-decisions")

local function render_preview(
	preview: heiko.InboxPreview,
	compact: boolean,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local title = ui.style(ui.text(preview.title), {text = "heading"})
	local leading: heiko.Piece = if compact
		then ui.style(ui.row({
			ui.style(ui.button("Back", nav.inbox_preview({kind = "back"}), "back"), {
				icon = "back",
				variant = "ghost",
			}),
			title,
		}), {spacing = "small"})
		else title
	local top_row: heiko.Piece = if preview.can_open_run
		then ui.style(ui.row({
			leading,
			ui.style(ui.button("Open the run", nav.inbox_preview({kind = "open_run"}), "open-run"), {
				kbd = "↵",
				variant = "ghost",
			}),
		}), {justify = "between"})
		else leading
	local header: heiko.Piece = if preview.caption ~= ""
		then ui.style(ui.stack({
			top_row,
			ui.style(ui.text(preview.caption), {text = "caption"}),
		}), {spacing = "small"})
		else top_row
	local body = children["native/inbox-preview-body"] or ui.text("")
	local footer_items: {heiko.Piece} = {}
	if #preview.answers > 0 then
		local answer_buttons: {heiko.Piece} = {}
		for _, answer in preview.answers do
			local btn_style: heiko.Style = if answer.primary
				then {tone = "info", variant = "primary"}
				else {variant = "secondary"}
			local btn = ui.style(
				ui.button(answer.label, nav.inbox_preview({kind = "answer", id = answer.id}), "answer-" .. answer.id),
				btn_style
			)
			table.insert(answer_buttons, btn)
		end
		table.insert(footer_items, ui.row(answer_buttons))
	end
	local reply = if preview.has_reply then children["native/inbox-preview-reply"] else nil
	if reply then
		table.insert(footer_items, reply)
		table.insert(
			footer_items,
			ui.style(
				ui.row({
					ui.style(ui.button("Send", nav.inbox_preview({kind = "send"}), "send"), {
						disabled = not preview.can_send,
						variant = "primary",
					}),
				}),
				{justify = "end"}
			)
		)
	end
	local content = ui.with_header(header, body)
	if #footer_items > 0 then
		return ui.with_footer(content, ui.style(ui.stack(footer_items), {spacing = "small"}))
	end
	return content
end

local function render(inbox: heiko.InboxList, window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local compact = window.viewport.width < 720
	if compact and window.inbox_preview then
		return render_preview(window.inbox_preview, true, nav, children)
	end
	local function tab(label: string, count: number, done: boolean): heiko.Piece
		local key = if done then "done" else "waiting"
		local tab_style: heiko.Style = {
			selected = inbox.showing_done == done,
			variant = "tab",
		}
		if not done and (inbox.loaded or count > 0) then
			tab_style.badge = tostring(count)
		end
		return ui.style(ui.button(label, nav.inbox({kind = "tab", done = done}), key), tab_style)
	end
	local tabs = ui.row({tab("Waiting", inbox.waiting, false), tab("Done", inbox.done, true)})
	local new_run = ui.style(ui.button("New run", nav.inbox({kind = "new_run"}), "new-run"), {
		icon = "plus",
		variant = "secondary",
	})
	local header = if compact then tabs else ui.style(ui.row({tabs, new_run}), {justify = "between"})
	local source: heiko.VirtualSource = {
		key = if inbox.showing_done then "inbox-done" else "inbox-waiting",
		count = inbox.count,
		revision = inbox.revision,
		row_height = 64,
		locate = function(_) return inbox.anchor_index end,
		read_rows = function(start, length)
			local rows: {heiko.VirtualRow} = {}
			for index = start, start + length - 1 do
				local entry = inbox.rows[index - inbox.start + 1]
				local name_style: heiko.Style = if entry.selectable
					then {selected = entry.selected}
					else {}
				if entry.mark then
					if entry.mark == "repo" or entry.mark == "issues" or entry.mark == "plug" then
						name_style.icon = entry.mark
					else
						name_style.mark = entry.mark
					end
				end
				local name: heiko.Piece = if entry.selectable
					then ui.style(ui.button(entry.title, nav.inbox({kind = "select", row = entry.id}), "open"), name_style)
					elseif entry.mark then ui.style(ui.text(entry.title), name_style)
					else ui.text(entry.title)
				local ts: heiko.Piece? = if entry.timestamp and entry.timestamp ~= ""
					then ui.style(ui.text(entry.timestamp), {text = "caption"})
					else nil
				local preview_btn: heiko.Piece? = if compact and entry.selectable
					then ui.button("Preview", nav.inbox({kind = "preview", row = entry.id}), "preview")
					else nil
				local trailing: heiko.Piece? = if ts and preview_btn
					then ui.style(ui.row({ts, preview_btn}), {spacing = "small"})
					else ts or preview_btn
				local heading: heiko.Piece = if trailing
					then ui.style(ui.row({name, trailing}), {justify = "between", spacing = "small"})
					else name
				local item = ui.style(ui.stack({heading, ui.style(ui.text(entry.caption), {text = "caption"})}), {spacing = "small"})
				table.insert(rows, {id = entry.id, content = item})
			end
			return {revision = inbox.revision, rows = rows}
		end,
	}
	local waiting = if not inbox.loaded then "Loading Inbox…" elseif inbox.showing_done then "No resolved items yet." else "All caught up."
	local direnv_inbox = if window.direnv_contributions ~= nil
		then direnv_contributions.render_inbox(window.direnv_contributions, nav, children)
		else nil
	local notices_inbox = if window.agents_notices ~= nil and #window.agents_notices.notices > 0
		then agents_notices.render(window.agents_notices, window, nav, children)
		else nil
	local mcp_inbox = if window.mcp_contributions ~= nil
		then mcp_contributions.render_inbox(window.mcp_contributions, nav)
		else nil
	local codemode_inbox = if window.codemode_decisions ~= nil
		then codemode_decisions.render_inbox(window.codemode_decisions, nav, children)
		else nil
	local inbox_banners: { heiko.Piece } = {}
	if notices_inbox ~= nil then
		table.insert(inbox_banners, notices_inbox)
	end
	if mcp_inbox ~= nil then
		table.insert(inbox_banners, mcp_inbox)
	end
	if codemode_inbox ~= nil then
		table.insert(inbox_banners, codemode_inbox)
	end
	if direnv_inbox ~= nil then
		table.insert(inbox_banners, direnv_inbox)
	end
	local top_banners: heiko.Piece? = if #inbox_banners == 1
		then inbox_banners[1]
		elseif #inbox_banners > 1 then ui.style(ui.stack(inbox_banners), { spacing = "small" })
		else nil
	local plugins = children["native/inbox-plugin-rows"]
	local body = if inbox.count > 0 then ui.virtual_list(source, window.virtual_lists[source.key]) else top_banners or plugins or ui.text(waiting)
	if inbox.count > 0 and top_banners then
		body = ui.with_header(top_banners, body)
	elseif inbox.count == 0 and top_banners and plugins then
		body = ui.with_footer(top_banners, plugins)
	end
	if inbox.count > 0 and plugins then
		body = ui.with_footer(body, plugins)
	end
	local list = ui.with_header(header, body)
	if compact then
		return list
	end
	local preview = if window.inbox_preview then render_preview(window.inbox_preview, false, nav, children) else nil
	return ui.split(list, preview or ui.text(if inbox.count > 0 then "Select an item to preview." else ""), if window.viewport.width >= 1100 then 320 else 256)
end

return table.freeze({render = render})
