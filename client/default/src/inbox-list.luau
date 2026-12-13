local heiko = require("heiko")
local ui = heiko.ui

local function render(inbox: heiko.InboxList, window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local compact = window.viewport.width < 720
	local function tab(label: string, count: number, done: boolean): heiko.Piece
		local key = if done then "done" else "waiting"
		local name = if inbox.loaded or count > 0 then string.format("%s (%d)", label, count) else label
		local control = ui.button(name, nav.inbox({kind = "tab", done = done}), key)
		return ui.style(control, {selected = inbox.showing_done == done})
	end
	local tabs = ui.row({tab("Waiting", inbox.waiting, false), tab("Done", inbox.done, true)})
	local header = if compact then tabs else ui.stack({tabs, ui.button("New run", nav.inbox({kind = "new_run"}), "new-run")})
	local source: heiko.VirtualSource = {
		key = if inbox.showing_done then "inbox-done" else "inbox-waiting",
		count = inbox.count,
		revision = inbox.revision,
		row_height = 112,
		locate = function(_) return inbox.anchor_index end,
		read_rows = function(start, length)
			local rows: {heiko.VirtualRow} = {}
			for index = start, start + length - 1 do
				local entry = inbox.rows[index - inbox.start + 1]
				local name = if entry.selectable
					then ui.style(ui.button(entry.title, nav.inbox({kind = "select", row = entry.id}), "open"), {selected = entry.selected})
					else ui.text(entry.title)
				local item = ui.style(ui.stack({name, ui.style(ui.text(entry.caption), {text = "caption"})}), {spacing = "small"})
				table.insert(rows, {id = entry.id, content = item})
			end
			return {revision = inbox.revision, rows = rows}
		end,
	}
	local waiting = if not inbox.loaded then "Loading Inbox…" elseif inbox.showing_done then "No resolved items yet." else "All caught up."
	local plugins = children["native/inbox-plugin-rows"]
	local body = if inbox.count > 0 then ui.virtual_list(source, window.virtual_lists[source.key]) else plugins or ui.text(waiting)
	if inbox.count > 0 and plugins then
		body = ui.with_footer(body, plugins)
	end
	local list = ui.with_header(header, body)
	if compact then
		return list
	end
	local preview = children["native/inbox-preview"]
	return ui.split(list, preview or ui.text(if inbox.count > 0 then "Select an item to preview." else ""), if window.viewport.width >= 1100 then 320 else 256)
end

return table.freeze({render = render})
