--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui
local KEY = "plugin-directory"

type Package = {
	kind: "package",
	name: string, description: string, status: string?, group: string?, revision: string,
	enabled: boolean, can_open: boolean, can_toggle: boolean, selected: boolean,
}

type Item = Package
	| { kind: "heading", label: string }
	| { kind: "message", text: string }
	| { kind: "role_choice", slot: string, candidate: string, preferred: boolean }
	| { kind: "title_choice", package: string, preferred: boolean }
	| { kind: "title_reset" }

type Entry = { id: string, item: Item }
type Directory = {
	revision: string, count: number, start: number,
	rows: { Entry },
	can_write: boolean, built_in_count: number, user_count: number,
}

local function compact_card(id: string, entry: Package): heiko.Piece
	local open = if entry.can_open
		then ui.style(
			ui.button(
				entry.name,
				kit.dispatch({ kind = "plugin_directory_open", package = id, revision = entry.revision }),
				"open"
			),
			{ variant = "ghost", selected = entry.selected }
		)
		else kit.body(entry.name)
	local status = if entry.enabled then "on" else "off"
	local toggle = if entry.can_toggle
		then ui.style(
			ui.button(
				status,
				kit.dispatch({
					kind = "plugin_directory_set_enabled",
					package = id,
					enabled = not entry.enabled,
					revision = entry.revision,
				}),
				"toggle"
			),
			{
				accessible_name = (if entry.enabled then "Disable " else "Enable ") .. entry.name,
				variant = "pill",
				selected = entry.enabled,
			}
		)
		else kit.caption(status)
	local pieces: {heiko.Piece} = {ui.style(ui.row({open, toggle}), {justify = "between", align = "center", spacing = "small"})}
	local description = entry.description
	if type(entry.status) == "string" and #entry.status > 0 then
		description = if #description > 0 then description .. " · " .. entry.status else entry.status
	end
	if #description > 0 then
		table.insert(pieces, kit.caption(description))
	end
	return kit.stack(pieces, "none")
end

local function rail_package(id: string, entry: Package): heiko.Piece
	local open = if entry.can_open
		then ui.style(
			ui.button(
				entry.name,
				kit.dispatch({ kind = "plugin_directory_open", package = id, revision = entry.revision }),
				"open"
			),
			{ variant = "ghost", selected = entry.selected, grow = true }
		)
		else ui.style(ui.text(entry.name), {text = "body", grow = true})
	if not entry.can_toggle then
		return ui.style(ui.row({open}), {align = "center", spacing = "none"})
	end
	local status = if entry.enabled then "on" else "off"
	local toggle = ui.style(
		ui.button(
			status,
			kit.dispatch({
				kind = "plugin_directory_set_enabled",
				package = id,
				enabled = not entry.enabled,
				revision = entry.revision,
			}),
			"toggle"
		),
		{
			accessible_name = (if entry.enabled then "Disable " else "Enable ") .. entry.name,
			variant = "pill",
			selected = entry.enabled,
		}
	)
	return ui.style(ui.row({open, toggle}), {justify = "between", align = "center", spacing = "small"})
end

local function choice(name: string, selected: boolean, action: heiko.Action, key: string): heiko.Piece
	return ui.style(ui.button(name, action, key), {
		accessible_name = if selected then name .. ", preferred" else name,
		selected = selected,
		variant = "check",
	})
end

local function row(id: string, item: Item, desktop_rail: boolean): heiko.Piece
	if item.kind == "heading" then
		if string.find(item.label, ".", 1, true) ~= nil then
			return kit.mono(item.label)
		end
		return ui.style(ui.text(item.label), {text = if desktop_rail then "caption" else "heading"})
	elseif item.kind == "message" then
		return kit.caption(item.text)
	elseif item.kind == "package" then
		return if desktop_rail then rail_package(id, item) else compact_card(id, item)
	elseif item.kind == "role_choice" then
		return choice(
			item.candidate,
			item.preferred,
			kit.dispatch({ kind = "plugin_directory_choose_role", slot = item.slot, candidate = item.candidate }),
			"choose-role"
		)
	elseif item.kind == "title_choice" then
		return choice(
			item.package,
			item.preferred,
			kit.dispatch({ kind = "plugin_directory_choose_title_policy", package = item.package }),
			"choose-title"
		)
	end
	return ui.style(
		ui.button("Reset to default", kit.dispatch({ kind = "plugin_directory_reset_title_policy" }), "reset-title"),
		{variant = "ghost"}
	)
end

local function find_selected_package(directory: Directory): (string?, Package?)
	local fallback_id: string? = nil
	local fallback_pkg: Package? = nil
	for _, entry in directory.rows do
		if entry.item.kind == "package" then
			if entry.item.selected then
				return entry.id, entry.item
			end
			if fallback_pkg == nil then
				fallback_id = entry.id
				fallback_pkg = entry.item
			end
		end
	end
	return fallback_id, fallback_pkg
end

local function rail_header(directory: Directory): heiko.Piece
	local built_in_group = ui.style(ui.row({
		kit.body("Built in"),
		kit.caption(tostring(directory.built_in_count)),
	}), {spacing = "small", align = "center"})
	local own_items: {heiko.Piece} = {kit.body("Your own")}
	if directory.user_count > 0 then
		table.insert(own_items, kit.caption(tostring(directory.user_count)))
	end
	local own_group = ui.style(ui.row(own_items), {spacing = "small", align = "center"})
	return ui.style(ui.row({built_in_group, own_group}), {justify = "between", align = "center", spacing = "small"})
end

local function right_pane_summary(directory: Directory): heiko.Piece
	local write_btn: heiko.Piece? = if directory.can_write
		then ui.style(ui.button("Write a plugin", kit.dispatch({ kind = "plugin_details_write_plugin" }), "write"), {variant = "secondary", icon = "plus"})
		else nil
	local selected_id, selected = find_selected_package(directory)
	if selected_id == nil or selected == nil then
		local empty_items: {heiko.Piece} = {
			kit.caption("Select a plugin to view its settings."),
		}
		if write_btn ~= nil then
			table.insert(empty_items, write_btn)
		end
		return kit.stack(empty_items, "normal")
	end

	local title_items: {heiko.Piece} = {kit.title(selected.name)}
	if write_btn ~= nil then
		table.insert(title_items, write_btn)
	end
	local header_lines: {heiko.Piece} = {
		ui.style(ui.row(title_items), {justify = "between", align = "center", spacing = "normal"}),
	}
	local description = selected.description
	if type(selected.status) == "string" and #selected.status > 0 then
		description = if #description > 0 then description .. " · " .. selected.status else selected.status
	end
	if #description > 0 then
		table.insert(header_lines, kit.caption(description))
	end

	local card_lines: {heiko.Piece} = {}
	local meta_parts: {string} = {}
	if type(selected.group) == "string" and #selected.group > 0 then
		table.insert(meta_parts, selected.group)
	end
	table.insert(meta_parts, if selected.enabled then "Active" else "Disabled")
	table.insert(card_lines, ui.style(ui.text(table.concat(meta_parts, " · ")), {
		text = "caption",
		tone = if selected.enabled then "good" else "neutral",
		mark = if selected.enabled then "done" else "idle",
	}))

	local actions: {heiko.Piece} = {}
	if selected.can_open then
		table.insert(actions, ui.style(
			ui.button(
				"Open settings",
				kit.dispatch({ kind = "plugin_directory_open", package = selected_id, revision = selected.revision }),
				"detail-open"
			),
			{ variant = "primary" }
		))
	end
	if selected.can_toggle then
		table.insert(actions, ui.style(
			ui.button(
				if selected.enabled then "Disable" else "Enable",
				kit.dispatch({
					kind = "plugin_directory_set_enabled",
					package = selected_id,
					enabled = not selected.enabled,
					revision = selected.revision,
				}),
				"detail-toggle"
			),
			{ variant = "secondary" }
		))
	end
	if #actions > 0 then
		table.insert(card_lines, ui.style(ui.row(actions), {spacing = "small", align = "center"}))
	end

	local card = ui.style(ui.stack(card_lines), {surface = "card", spacing = "normal"})
	return ui.with_header(
		kit.stack(header_lines, "small"),
		kit.stack({card}, "normal")
	)
end

local function render(
	dir: Directory,
	viewport: heiko.VirtualViewport?,
	releases: heiko.Piece?,
	is_desktop: boolean
): heiko.Piece
	local list = kit.virtual_list({
		key = KEY,
		count = dir.count,
		revision = dir.revision,
		start = dir.start,
		row_height = if is_desktop then 36 else 56,
		rows = dir.rows,
		viewport = viewport,
		id = kit.row_id,
		render_row = function(entry: Entry)
			return row(entry.id, entry.item, is_desktop)
		end,
	})

	if is_desktop then
		local left_rail = ui.with_header(rail_header(dir), list)
		local right_pane = right_pane_summary(dir)
		if releases ~= nil then
			right_pane = ui.with_footer(right_pane, releases)
		end
		return ui.with_header(
			kit.heading("Plugins"),
			ui.split(left_rail, right_pane, 260)
		)
	end

	local heading: {heiko.Piece} = {kit.heading("Plugins")}
	if dir.can_write then
		table.insert(heading, ui.style(ui.button("Write a plugin", kit.dispatch({ kind = "plugin_details_write_plugin" }), "write"), {variant = "secondary", icon = "plus"}))
	end
	local content = ui.with_header(
		ui.style(ui.row(heading), {justify = "between", align = "center", spacing = "normal"}),
		list
	)
	return if releases then ui.with_footer(content, releases) else content
end

return table.freeze({render = render})
