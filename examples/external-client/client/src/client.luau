--!strict
local heiko = require("heiko")
local helper = require("helper")
local ui = heiko.ui
local tasks = heiko.services.tasks

type InboxRow = index<index<heiko.InboxList, "rows">, number>

type InboxGroup = {
	key: string,
	label: string,
	rows: { InboxRow },
}

local shortcuts: { heiko.Shortcut } = {
	{ chord = "mod+shift+k", control = "open-checklist" },
}

local function render_inbox_preview(
	preview: heiko.InboxPreview,
	compact: boolean,
	navigation: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local header_controls: { heiko.Piece } = {}
	if compact then
		table.insert(
			header_controls,
			ui.button("Back", navigation.inbox_preview({ kind = "back" }), "external-inbox-preview-back")
		)
	end
	if preview.can_open_run then
		table.insert(
			header_controls,
			ui.button("Open the run", navigation.inbox_preview({ kind = "open_run" }), "external-inbox-preview-open-run")
		)
	end

	local header_items: { heiko.Piece } = {
		ui.style(ui.text(helper.inbox_detail_banner()), { text = "caption" }),
	}
	if #header_controls > 0 then
		table.insert(header_items, ui.row(header_controls))
	end
	table.insert(header_items, ui.style(ui.text(preview.title), { text = "heading" }))
	if preview.caption ~= "" then
		table.insert(header_items, ui.style(ui.text(preview.caption), { text = "caption" }))
	end
	local header = ui.style(ui.stack(header_items), { spacing = "small" })

	local detail_body = children["native/inbox-preview-body"] or ui.text("")
	local footer_items: { heiko.Piece } = {}
	if #preview.answers > 0 then
		local answer_buttons: { heiko.Piece } = {}
		for _, answer in preview.answers do
			local btn = ui.button(
				answer.label,
				navigation.inbox_preview({ kind = "answer", id = answer.id }),
				"external-inbox-preview-answer-" .. answer.id
			)
			if answer.primary then
				btn = ui.style(btn, { tone = "info" })
			end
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
				ui.button("Send", navigation.inbox_preview({ kind = "send" }), "external-inbox-preview-send"),
				{ disabled = not preview.can_send }
			)
		)
	end

	local content = ui.with_header(header, detail_body)
	if #footer_items > 0 then
		return ui.with_footer(content, ui.style(ui.stack(footer_items), { spacing = "small" }))
	end
	return content
end

local function render_inbox_row(
	entry: InboxRow,
	compact: boolean,
	navigation: heiko.Navigation,
	key_prefix: string
): heiko.Piece
	local name: heiko.Piece = if entry.selectable
		then ui.style(
			ui.button(
				entry.title,
				navigation.inbox({ kind = "select", row = entry.id }),
				key_prefix .. "select-" .. entry.id
			),
			{ selected = entry.selected }
		)
		else ui.text(entry.title)
	local heading: heiko.Piece = if compact and entry.selectable
		then ui.row({
			name,
			ui.button(
				"Preview",
				navigation.inbox({ kind = "preview", row = entry.id }),
				key_prefix .. "preview-" .. entry.id
			),
		})
		else name
	return ui.style(
		ui.stack({
			heading,
			ui.style(ui.text(entry.caption), { text = "caption" }),
		}),
		{ spacing = "small" }
	)
end

local function group_waiting_rows(inbox: heiko.InboxList): { InboxGroup }
	local by_key: { [string]: InboxGroup } = {}
	for _, entry in inbox.rows do
		local key, label = helper.inbox_group_for_caption(entry.caption)
		local group = by_key[key]
		if group == nil then
			group = { key = key, label = label, rows = {} }
			by_key[key] = group
		end
		table.insert(group.rows, entry)
	end

	local ordered: { InboxGroup } = {}
	for _, key in helper.inbox_group_order() do
		local group = by_key[key]
		if group ~= nil then
			table.insert(ordered, group)
		end
	end
	return ordered
end

local function render_inbox(
	inbox: heiko.InboxList,
	window: heiko.Window,
	navigation: heiko.Navigation,
	children: heiko.RootChildren
): (heiko.Piece, { heiko.Overlay })
	local compact = window.viewport.width < 720
	if compact and window.inbox_preview then
		return render_inbox_preview(window.inbox_preview, true, navigation, children), {}
	end

	local function tab(label: string, count: number, done: boolean): heiko.Piece
		local key = if done then "external-inbox-done" else "external-inbox-waiting"
		local name = if inbox.loaded or count > 0 then string.format("%s (%d)", label, count) else label
		local control = ui.button(name, navigation.inbox({ kind = "tab", done = done }), key)
		return ui.style(control, { selected = inbox.showing_done == done })
	end

	local tabs = ui.row({ tab("Waiting", inbox.waiting, false), tab("Done", inbox.done, true) })
	local header: heiko.Piece = if compact
		then tabs
		else ui.stack({
			tabs,
			ui.button("New run", navigation.inbox({ kind = "new_run" }), "external-inbox-new-run"),
		})

	local overlays: { heiko.Overlay } = {}
	local plugins = children["native/inbox-plugin-rows"]
	local list_body: heiko.Piece

	if inbox.count == 0 then
		local empty_msg = if not inbox.loaded
			then "Loading Inbox…"
			elseif inbox.showing_done then "No resolved items yet."
			else "All caught up."
		list_body = plugins or ui.text(empty_msg)
	elseif inbox.showing_done then
		local done_items: { heiko.Piece } = {}
		for _, entry in inbox.rows do
			table.insert(done_items, render_inbox_row(entry, compact, navigation, "external-inbox-done-"))
		end
		list_body = ui.style(ui.stack(done_items), { spacing = "small" })
	else
		local groups = group_waiting_rows(inbox)
		local group_pieces: { heiko.Piece } = {}
		for _, group in groups do
			local overlay_id = "external-inbox-collapsed-" .. group.key
			local anchor_key = "external-inbox-collapse-" .. group.key
			local section_items: { heiko.Piece } = {
				ui.row({
					ui.style(
						ui.text(string.format("Group: %s (%d)", group.label, #group.rows)),
						{ text = "heading" }
					),
					ui.button("Collapse " .. group.label, navigation.open_overlay(overlay_id), anchor_key),
				}),
			}
			for _, entry in group.rows do
				table.insert(section_items, render_inbox_row(entry, compact, navigation, "external-inbox-"))
			end
			table.insert(group_pieces, ui.style(ui.stack(section_items), { spacing = "small" }))

			local overlay_sections: { heiko.Piece } = {}
			for _, other in groups do
				if other.key == group.key then
					table.insert(
						overlay_sections,
						ui.row({
							ui.style(
								ui.text(string.format("Collapsed: %s (%d)", other.label, #other.rows)),
								{ text = "caption" }
							),
							ui.button(
								"Expand " .. other.label,
								navigation.dismiss_overlay(overlay_id),
								"external-inbox-expand-" .. other.key
							),
						})
					)
				else
					local other_items: { heiko.Piece } = {
						ui.style(
							ui.text(string.format("Group: %s (%d)", other.label, #other.rows)),
							{ text = "heading" }
						),
					}
					for _, entry in other.rows do
						table.insert(
							other_items,
							render_inbox_row(
								entry,
								compact,
								navigation,
								"external-inbox-ov-" .. group.key .. "-"
							)
						)
					end
					table.insert(overlay_sections, ui.style(ui.stack(other_items), { spacing = "small" }))
				end
			end

			table.insert(
				overlays,
				ui.overlay({
					id = overlay_id,
					anchor = anchor_key,
					label = "Collapsed " .. group.label,
					kind = "sheet",
					content = ui.style(ui.stack(overlay_sections), { spacing = "normal" }),
				})
			)
		end

		list_body = ui.style(ui.stack(group_pieces), { spacing = "normal" })
		if plugins then
			list_body = ui.with_footer(list_body, plugins)
		end
	end

	local list = ui.with_header(header, list_body)
	if compact then
		return list, overlays
	end
	local preview = if window.inbox_preview
		then render_inbox_preview(window.inbox_preview, false, navigation, children)
		else nil
	local detail = preview or ui.text(if inbox.count > 0 then "Select an item to preview." else "")
	return ui.split(list, detail, if window.viewport.width >= 1100 then 360 else 280), overlays
end

local function render_root(
	window: heiko.Window,
	navigation: heiko.Navigation,
	body: heiko.Piece,
	children: heiko.RootChildren
): heiko.Piece | heiko.WindowLayout
	local compact = window.viewport.width < 720
	local bar_items: { heiko.Piece } = {
		ui.style(ui.text(helper.root_banner()), { text = "heading" }),
		ui.button("Back", navigation.back(), "external-back"),
	}

	if not compact then
		table.insert(
			bar_items,
			ui.button("Inbox", navigation.go({ route = "inbox", done = false }), "external-nav-inbox")
		)

		for _, run in window.navigation.runs do
			table.insert(
				bar_items,
				ui.style(
					ui.button(run.title, navigation.run(run.id), "external-run-" .. run.id),
					{ selected = run.selected }
				)
			)
		end

		for _, page in window.project_pages do
			local key = if page.address.page == "tasks"
				then "open-checklist"
				else "external-page-" .. page.address.page
			table.insert(
				bar_items,
				ui.button(
					page.title,
					navigation.go({ route = "plugin", address = page.address }),
					key
				)
			)
		end
	end

	local top_bar = ui.style(ui.row(bar_items), { spacing = "small" })

	local main: heiko.Piece
	local overlays: { heiko.Overlay } = {}
	if children.page then
		main = children.page
	elseif window.inbox then
		main, overlays = render_inbox(window.inbox, window, navigation, children)
	elseif window.run_chrome then
		local chrome = window.run_chrome
		local header_items: { heiko.Piece } = {
			ui.style(ui.text(chrome.title), { text = "heading" }),
		}
		for _, slot in window.slots do
			if slot.point == "run_status" then
				local child = children[slot.name]
				if child then
					table.insert(header_items, child)
				end
			end
		end
		local run_header: heiko.Piece = {
			piece = "stack",
			key = "external-run-header",
			children = header_items,
		}
		local composer = children["composer"]
		local run_body: heiko.Piece = if composer ~= nil
			then ui.with_footer(ui.text(""), composer)
			else ui.text("")
		main = ui.with_header(run_header, run_body)
	else
		main = body
	end

	local content = ui.with_header(top_bar, main)
	if #overlays > 0 then
		return ui.window(content, overlays)
	end
	return content
end

local function render_composer(props: heiko.ComposerProps, base: heiko.ComposerBase): heiko.Piece | heiko.ComposerBase
	if props.compact then
		return ui.stack({ base })
	end
	return ui.style(
		ui.stack({
			ui.style(ui.text(helper.composer_hint()), { text = "caption" }),
			base,
		}),
		{ spacing = "small" }
	)
end

local function render_status(run: heiko.RunStatusProps): heiko.StatusLine?
	return ui.status_line(helper.status_label(), run.issue or "Active")
end

return ui.contributions({
	ui.root({
		id = "window",
		shortcuts = shortcuts,
		render = render_root,
	}),
	ui.project_page({
		id = "tasks",
		title = "Checklist",
		body = tasks.list():each(function(task: index<heiko.ServiceRows, "tasks">)
			if task.done then
				return ui.text("Completed " .. task.title)
			end
			return ui.button("Finish " .. task.title, tasks.finish(task))
		end),
	}),
	ui.run_status({
		id = "checklist-status",
		render = render_status,
	}),
	ui.replace.composer({
		id = "composer",
		render = render_composer,
	}),
})
