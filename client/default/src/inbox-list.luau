--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")
local direnv_contributions = require("direnv-contributions")
local agents_notices = require("agents-notices")
local mcp_contributions = require("mcp-contributions")

local function render_preview(
	preview: heiko.InboxPreview,
	compact: boolean,
	children: heiko.RootChildren
): heiko.Piece
	local title = ui.style(ui.text(preview.title), {text = "heading"})
	local leading: heiko.Piece = if compact
		then ui.style(ui.row({
			ui.style(ui.button("Back", kit.dispatch({kind = "inbox_preview_back"}), "back"), {
				icon = "back",
				variant = "ghost",
			}),
			title,
		}), {spacing = "small"})
		else title
	local top_row: heiko.Piece = if preview.can_open_run
		then ui.style(ui.row({
			leading,
			ui.style(ui.button("Open the run", kit.dispatch({kind = "inbox_preview_open_run"}), "open-run"), {
				kbd = "↵",
				variant = "ghost",
			}),
		}), {justify = "between"})
		else leading
	local header: heiko.Piece = if type(preview.caption) == "string" and #preview.caption > 0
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
				ui.button(answer.label, kit.dispatch({kind = "inbox_preview_answer", id = answer.id}), "answer-" .. answer.id),
				btn_style
			)
			table.insert(answer_buttons, btn)
		end
		table.insert(footer_items, ui.row(answer_buttons))
	end
	local reply = if preview.has_reply then children["native/inbox-preview-reply"] else nil
	if reply then
		local send_btn = ui.style(ui.button("Send", kit.dispatch({kind = "inbox_preview_send"}), "send"), {
			variant = "primary",
		})
		table.insert(
			footer_items,
			ui.style(
				ui.row({
					ui.style(ui.stack({reply}), {grow = true}),
					send_btn,
				}),
				{align = "end", spacing = "normal"}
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
	local state = (window :: any).state
	local inbox_view: heiko.InboxList = (state and state.inbox_list) or inbox
	local preview_view: heiko.InboxPreview? = (state and state.inbox_preview) or window.inbox_preview
	local compact = window.viewport.width < 720
	if compact and preview_view then
		return render_preview(preview_view, true, children)
	end
	local function tab(label: string, count: number, done: boolean): heiko.Piece
		local key = if done then "done" else "waiting"
		local tab_style: heiko.Style = {
			selected = inbox_view.showing_done == done,
			variant = "tab",
		}
		if not done and (inbox_view.loaded or count > 0) then
			tab_style.badge = tostring(count)
		end
		return ui.style(ui.button(label, kit.dispatch({kind = "inbox_tab", done = done}), key), tab_style)
	end
	local tabs = ui.row({tab("Waiting", inbox_view.waiting, false), tab("Done", inbox_view.done, true)})
	local new_run = ui.style(ui.button("New run", kit.dispatch({kind = "inbox_new_run"}), "new-run"), {
		icon = "plus",
		variant = "secondary",
	})
	local header = if compact then tabs else ui.style(ui.row({tabs, new_run}), {justify = "between"})
	local source: heiko.VirtualSource = {
		key = if inbox_view.showing_done then "inbox-done" else "inbox-waiting",
		count = inbox_view.count,
		revision = inbox_view.revision,
		row_height = if compact then 84 else 68,
		locate = function(anchor: string): number?
			for i, entry in inbox_view.rows do
				if entry.id == anchor then
					return inbox_view.start + i - 1
				end
			end
			return inbox_view.anchor_index
		end,
		read_rows = function(start, length)
			local rows: {heiko.VirtualRow} = {}
			for index = start, start + length - 1 do
				local entry = inbox_view.rows[index - inbox_view.start + 1]
				if entry ~= nil then
					local name_style: heiko.Style = if entry.selectable
						then {grow = true, selected = entry.selected, variant = "ghost"}
						else {grow = true}
					-- A waiting row says its run's state; a resolved one is done.
					name_style.mark = if type(entry.status) == "string"
						then kit.run_group(entry.status, "inbox")
						else "done"
					local name: heiko.Piece = if entry.selectable
						then ui.style(ui.button(entry.title, kit.dispatch({kind = "inbox_select", row = entry.id}), "open"), name_style)
						else ui.style(ui.text(entry.title), name_style)
					local ts: heiko.Piece? = if type(entry.timestamp) == "string" and #entry.timestamp > 0
						then ui.style(ui.text(entry.timestamp), {text = "caption"})
						else nil
					local preview_btn: heiko.Piece? = if compact and entry.selectable
						then ui.button("Preview", kit.dispatch({kind = "inbox_preview", row = entry.id}), "preview")
						else nil
					local trailing: heiko.Piece? = if ts and preview_btn
						then ui.style(ui.row({ts, preview_btn}), {spacing = "small"})
						else ts or preview_btn
					local heading: heiko.Piece = if trailing
						then ui.style(ui.row({name, trailing}), {align = "center", spacing = "small"})
						else name
					local item_style: heiko.Style = if compact
						then {spacing = "none"}
						else {spacing = "none", surface = "inset"}
					local item = ui.style(
						ui.stack({heading, ui.style(ui.text(entry.caption), {text = "caption"})}),
						item_style
					)
					table.insert(rows, {id = entry.id, content = item})
				end
			end
			return {revision = inbox_view.revision, rows = rows}
		end,
	}
	local waiting = if not inbox_view.loaded then "Loading Inbox…" elseif inbox_view.showing_done then "No resolved items yet." else "All caught up."
	local show_pending = not inbox_view.showing_done
	local state: any = (window :: any).state
	local direnv_inbox = if show_pending and state ~= nil and state.direnv_contributions ~= nil
		then direnv_contributions.render_inbox(state.direnv_contributions, nav, children)
		else nil
	local notices_inbox = if show_pending and state ~= nil and state.agents_notices ~= nil and #state.agents_notices.notices > 0
		then agents_notices.render(state.agents_notices, window, nav, children)
		else nil
	local mcp_inbox = if show_pending and state ~= nil and state.mcp_contributions ~= nil
		then mcp_contributions.render_inbox(state.mcp_contributions, nav)
		else nil
	local plugins = if show_pending then children["native/inbox-plugin-rows"] else nil
	local inbox_banners: { heiko.Piece } = {}
	if notices_inbox ~= nil then
		table.insert(inbox_banners, notices_inbox)
	end
	if mcp_inbox ~= nil and plugins == nil then
		table.insert(inbox_banners, ui.style(ui.stack({mcp_inbox}), {spacing = "small", surface = "card"}))
	end
	if direnv_inbox ~= nil then
		table.insert(inbox_banners, direnv_inbox)
	end
	local top_banners: heiko.Piece? = if #inbox_banners == 1
		then inbox_banners[1]
		elseif #inbox_banners > 1 then ui.style(ui.stack(inbox_banners), { spacing = "small" })
		else nil
	local body = if inbox_view.count > 0 then ui.virtual_list(source, window.virtual_lists[source.key]) else top_banners or plugins or ui.text(waiting)
	if inbox_view.count > 0 and top_banners then
		body = ui.with_header(top_banners, body)
	elseif inbox_view.count == 0 and top_banners and plugins then
		body = ui.with_footer(top_banners, plugins)
	end
	if inbox_view.count > 0 and plugins then
		body = ui.with_footer(body, plugins)
	end
	local list = ui.with_header(header, body)
	if compact then
		return list
	end
	local preview = if preview_view then render_preview(preview_view, false, children) else nil
	return ui.split(list, preview or ui.text(if inbox_view.count > 0 then "Select an item to preview." else ""), if window.viewport.width >= 1100 then 320 else 256)
end

return table.freeze({render = render})
