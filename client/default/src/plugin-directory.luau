--!strict

local heiko = require("heiko")
local kit = require("ui-kit")
local ui = heiko.ui
local KEY = "plugin-directory"

local function compact_card(id: string, entry: heiko.DirectoryPackage): heiko.Piece
	local open = if entry.can_open
		then ui.style(
			ui.button(
				entry.name,
				kit.dispatch({ kind = "plugin_directory_open", package = id, revision = entry.revision }),
				"open"
			),
			{ variant = "ghost", selected = entry.selected }
		)
		else ui.style(ui.text(entry.name), {text = "body"})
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
		else ui.style(ui.text(status), {text = "caption"})
	local pieces: {heiko.Piece} = {ui.style(ui.row({open, toggle}), {justify = "between", align = "center", spacing = "small"})}
	local description = entry.description
	if type(entry.status) == "string" and #entry.status > 0 then
		description = if #description > 0 then description .. " · " .. entry.status else entry.status
	end
	if #description > 0 then
		table.insert(pieces, ui.style(ui.text(description), {text = "caption"}))
	end
	return ui.style(ui.stack(pieces), {spacing = "none"})
end

local function rail_package(id: string, entry: heiko.DirectoryPackage): heiko.Piece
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

local function row(id: string, item: heiko.DirectoryItem, desktop_rail: boolean): heiko.Piece
	if item.kind == "heading" then
		if string.find(item.label, ".", 1, true) ~= nil then
			return ui.style(ui.text(item.label), {text = "mono"})
		end
		return ui.style(ui.text(item.label), {text = if desktop_rail then "caption" else "heading"})
	elseif item.kind == "message" then
		return ui.style(ui.text(item.text), {text = "caption"})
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

local function find_selected_package(directory: heiko.PluginDirectory): (string?, heiko.DirectoryPackage?)
	local fallback_id: string? = nil
	local fallback_pkg: heiko.DirectoryPackage? = nil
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

local function rail_header(directory: heiko.PluginDirectory): heiko.Piece
	local built_in_group = ui.style(ui.row({
		ui.style(ui.text("Built in"), {text = "body"}),
		ui.style(ui.text(tostring(directory.built_in_count)), {text = "caption"}),
	}), {spacing = "small", align = "center"})
	local own_items: {heiko.Piece} = {ui.style(ui.text("Your own"), {text = "body"})}
	if directory.user_count > 0 then
		table.insert(own_items, ui.style(ui.text(tostring(directory.user_count)), {text = "caption"}))
	end
	local own_group = ui.style(ui.row(own_items), {spacing = "small", align = "center"})
	return ui.style(ui.row({built_in_group, own_group}), {justify = "between", align = "center", spacing = "small"})
end

local function right_pane_summary(directory: heiko.PluginDirectory): heiko.Piece
	local write_btn: heiko.Piece? = if directory.can_write
		then ui.style(ui.button("Write a plugin", kit.dispatch({ kind = "plugin_directory_write" }), "write"), {variant = "secondary", icon = "plus"})
		else nil
	local selected_id, selected = find_selected_package(directory)
	if selected_id == nil or selected == nil then
		local empty_items: {heiko.Piece} = {
			ui.style(ui.text("Select a plugin to view its settings."), {text = "caption"}),
		}
		if write_btn ~= nil then
			table.insert(empty_items, write_btn)
		end
		return ui.style(ui.stack(empty_items), {spacing = "normal"})
	end

	local title_items: {heiko.Piece} = {ui.style(ui.text(selected.name), {text = "title"})}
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
		table.insert(header_lines, ui.style(ui.text(description), {text = "caption"}))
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
		ui.style(ui.stack(header_lines), {spacing = "small"}),
		ui.style(ui.stack({card}), {spacing = "normal"})
	)
end

local function render(
	directory: heiko.PluginDirectory,
	viewport: heiko.VirtualViewport?,
	nav: heiko.Navigation,
	releases: heiko.Piece?,
	window: heiko.Window?,
	children: heiko.RootChildren?
): heiko.Piece
	local state = if window ~= nil then (window :: any).state else nil
	local dir: heiko.PluginDirectory = (state and state.plugin_directory) or directory
	local is_desktop = if window ~= nil then window.viewport.width >= 720 else not dir.compact
	local source: heiko.VirtualSource = {
		key = KEY,
		count = dir.count,
		revision = dir.revision,
		row_height = if is_desktop then 36 else 56,
		locate = function(anchor: string): number?
			for i, entry in dir.rows do
				if entry.id == anchor then
					return dir.start + i - 1
				end
			end
			return dir.anchor_index
		end,
		read_rows = function(start, length)
			local rows: {heiko.VirtualRow} = {}
			for index = start, start + length - 1 do
				local entry = dir.rows[index - dir.start + 1]
				if entry ~= nil then
					table.insert(rows, {id = entry.id, content = row(entry.id, entry.item, is_desktop)})
				end
			end
			return {revision = dir.revision, rows = rows}
		end,
	}

	if is_desktop then
		local left_rail = ui.with_header(rail_header(dir), ui.virtual_list(source, viewport))
		local right_pane: heiko.Piece
		local state: any = if window ~= nil then (window :: any).state else nil
		if window ~= nil and state ~= nil and state.plugin_details ~= nil and children ~= nil then
			right_pane = require("plugin-details").render(state.plugin_details, window, nav, children)
		else
			right_pane = right_pane_summary(dir)
		end
		if releases ~= nil then
			right_pane = ui.with_footer(right_pane, releases)
		end
		return ui.with_header(
			ui.style(ui.text("Plugins"), {text = "heading"}),
			ui.split(left_rail, right_pane, 260)
		)
	end

	local heading: {heiko.Piece} = {ui.style(ui.text("Plugins"), {text = "heading"})}
	if dir.can_write then
		table.insert(heading, ui.style(ui.button("Write a plugin", kit.dispatch({ kind = "plugin_directory_write" }), "write"), {variant = "secondary", icon = "plus"}))
	end
	local content = ui.with_header(
		ui.style(ui.row(heading), {justify = "between", align = "center", spacing = "normal"}),
		ui.virtual_list(source, viewport)
	)
	return if releases then ui.with_footer(content, releases) else content
end

return table.freeze({render = render})
