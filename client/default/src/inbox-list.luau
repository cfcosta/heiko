--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local direnv_contributions = require("./direnv-contributions")
local agents_notices = require("./agents-notices")
local team = require("./agent-team")

type Row = {
	id: string, run: string?, title: string, caption: string, selected: boolean, status: kit.RunWord, timestamp: string?,
}
type Inbox = {
	revision: string, waiting: number, done: number, showing_done: boolean, loaded: boolean, rows: { Row },
}
type Preview = {
	title: string, caption: string, run: string?, answers: { { id: string, label: string, primary: boolean } },
}

local function render_preview(
	preview: Preview,
	narrow: boolean,
	children: heiko.RootChildren
): heiko.Piece
	local leading = kit.heading(preview.title)
	local top_row = leading
	if preview.run then
		local open = ui.style(ui.button("Open the run", kit.dispatch({kind = "inbox_preview_open_run", run = preview.run}), "open-run"), {
			kbd = "↵", variant = "ghost",
		})
		top_row = if narrow then kit.stack({leading, open}, "small")
			else ui.style(ui.row({ui.style(ui.stack({leading}), {grow = true}), open}), {justify = "between"})
	end
	local header: heiko.Piece = if #preview.caption > 0
		then kit.stack({
			top_row,
			kit.caption(preview.caption),
		}, "small")
		else top_row
	local native_body = children["native/inbox-preview-body"]
	local body: heiko.Piece = if native_body and preview.run
		then ui.style(
			{
				piece = "stack",
				key = "inbox-preview-" .. preview.run,
				children = { native_body },
			},
			{ spacing = "none", stick_bottom = true }
		)
		else native_body or ui.text("")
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
		table.insert(footer_items, if narrow then kit.stack(answer_buttons, "small") else kit.row(answer_buttons, "small"))
	end
	local reply = children.composer
	if reply then
		local send_btn = ui.style(ui.button("Send", kit.dispatch({kind = "inbox_preview_send", run = preview.run}), "send"), {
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
		return ui.with_footer(content, kit.stack(footer_items, "small"))
	end
	return content
end

local function row(entry: Row, compact: boolean): heiko.Piece
	local name_style: heiko.Style = {grow = true, selected = entry.selected, variant = "ghost", mark = entry.status}
	local name = ui.style(ui.button(entry.title, kit.dispatch({kind = "inbox_select", row = entry.id}), "open"), name_style)
	local ts: heiko.Piece? = if entry.timestamp
		then kit.caption(entry.timestamp)
		else nil
	local preview_btn: heiko.Piece? = if compact and entry.run
		then ui.button("Preview", kit.dispatch({kind = "inbox_preview", row = entry.id}), "preview")
		else nil
	local trailing: heiko.Piece? = if ts and preview_btn
		then kit.row({ts, preview_btn}, "small")
		else ts or preview_btn
	-- The title flexes horizontally even when a row has no timestamp.
	local heading = ui.style(ui.row(if trailing then { name, trailing } else { name }), {
		align = "center", spacing = "small",
	})
	local item_style: heiko.Style = if compact
		then {spacing = "none"}
		else {spacing = "none", surface = "inset"}
	return ui.style(
		ui.stack({heading, kit.caption(entry.caption)}),
		item_style
	)
end

local function render(inbox_view: Inbox, window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local state = window.state
	local preview_view: Preview? = state.inbox_preview
	local compact = state.phone_navigation ~= nil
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
	local empty_body: heiko.Piece
	if not inbox_view.loaded then
		empty_body = kit.caption("Loading Inbox…")
	elseif inbox_view.showing_done then
		empty_body = ui.style(
			ui.stack({
				kit.heading("No resolved items yet."),
				kit.caption("Finished questions and completed runs appear here."),
			}),
			{ spacing = "small", align = "start", max_width = 480 }
		)
	else
		empty_body = ui.style(
			ui.stack({
				kit.heading("All caught up"),
				kit.body("Runs waiting for your input and completed updates appear here."),
				ui.style(
					ui.button("New run", kit.dispatch({kind = "inbox_new_run"}), "inbox-empty-new-run"),
					{ icon = "plus", variant = "primary" }
				),
			}),
			{ spacing = "normal", align = "start", max_width = 480 }
		)
	end
	local show_pending = not inbox_view.showing_done
	local env: heiko.DirenvContributions? = state.direnv_contributions
	local notices: agents_notices.View? = state.agents and state.agents.notices
	local direnv_inbox = if show_pending and env
		then direnv_contributions.render_inbox(env, nav, children)
		else nil
	local apps = team.apps(window, children, "inline")
	local split = not compact and (preview_view ~= nil or apps ~= nil or #inbox_view.rows > 0)
	local notices_inbox = if show_pending and notices
		then agents_notices.render(notices, window, nav, children, split)
		else nil
	local plugins = if show_pending then children["native/inbox-plugin-rows"] else nil
	local inbox_banners: { heiko.Piece } = {}
	if notices_inbox ~= nil then
		table.insert(inbox_banners, notices_inbox)
	end
	if direnv_inbox ~= nil then
		table.insert(inbox_banners, direnv_inbox)
	end
	local body: heiko.Piece? = if #inbox_banners == 1
		then inbox_banners[1]
		elseif #inbox_banners > 1 then kit.stack(inbox_banners, "small")
		else nil
	if #inbox_view.rows > 0 then
		local key = if inbox_view.showing_done then "inbox-done" else "inbox-waiting"
		local items = kit.virtual_list({
			key = key,
			count = #inbox_view.rows,
			revision = inbox_view.revision,
			row_height = if compact then 84 else 68,
			rows = inbox_view.rows,
			start = 0,
			viewport = window.virtual_lists[key],
			id = kit.row_id,
			render_row = function(entry: Row) return row(entry, compact) end,
		})
		body = if body then ui.with_header(body, items) else items
	end
	if plugins then
		body = if body then ui.with_footer(body, plugins) else plugins
	end
	if not body and apps then
		return ui.with_header(header, apps)
	end
	local list = ui.with_header(header, body or empty_body)
	if not split then
		return list
	end
	local preview = if preview_view then render_preview(preview_view, window.viewport.width < 960, children) else nil
	return ui.split(list, preview or apps or ui.text("Select an item to preview."), if window.viewport.width >= 1100 then 320 else 256)
end

return table.freeze({render = render})
