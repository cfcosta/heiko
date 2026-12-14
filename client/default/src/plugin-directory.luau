--!strict

local heiko = require("heiko")
local ui = heiko.ui
local KEY = "plugin-directory"

local function card(id: string, entry: heiko.DirectoryPackage, bind: (heiko.PluginDirectoryAction) -> heiko.Action): heiko.Piece
	local open = if entry.can_open then ui.button(entry.name, bind({kind = "open", package = id}), "open")
		else ui.style(ui.text(entry.name), {text = "body"})
	local status = if entry.enabled then "on" else "off"
	local toggle = if entry.can_toggle
		then ui.style(ui.button(status, bind({kind = "set_enabled", package = id, enabled = not entry.enabled}), "toggle"), {
			accessible_name = (if entry.enabled then "Disable " else "Enable ") .. entry.name,
			variant = "pill",
			selected = entry.enabled,
		})
		else ui.style(ui.text(status), {text = "caption"})
	local pieces: {heiko.Piece} = {ui.style(ui.row({open, toggle}), {justify = "between", align = "center", spacing = "small"})}
	local description = entry.description
	if entry.status then
		description = if #description > 0 then description .. " · " .. entry.status else entry.status
	end
	if #description > 0 then
		table.insert(pieces, ui.style(ui.text(description), {text = "caption"}))
	end
	return ui.style(ui.stack(pieces), {spacing = "none"})
end

local function choice(name: string, selected: boolean, action: heiko.Action, key: string): heiko.Piece
	return ui.style(ui.button(name, action, key), {
		accessible_name = if selected then name .. ", preferred" else name,
		selected = selected,
		variant = "check",
	})
end

local function row(id: string, item: heiko.DirectoryItem, bind: (heiko.PluginDirectoryAction) -> heiko.Action): heiko.Piece
	if item.kind == "heading" then
		if string.find(item.label, ".", 1, true) ~= nil then
			return ui.style(ui.text(item.label), {text = "mono"})
		end
		return ui.style(ui.text(item.label), {text = "heading"})
	elseif item.kind == "message" then
		return ui.style(ui.text(item.text), {text = "caption"})
	elseif item.kind == "package" then
		return card(id, item, bind)
	elseif item.kind == "role_choice" then
		return choice(item.candidate, item.preferred, bind({kind = "choose_role", slot = item.slot, candidate = item.candidate}), "choose-role")
	elseif item.kind == "title_choice" then
		return choice(item.package, item.preferred, bind({kind = "choose_title_policy", package = item.package}), "choose-title")
	end
	return ui.style(ui.button("Reset to default", bind({kind = "reset_title_policy"}), "reset-title"), {variant = "ghost"})
end

local function render(directory: heiko.PluginDirectory, viewport: heiko.VirtualViewport?, nav: heiko.Navigation, releases: heiko.Piece?): heiko.Piece
	local bind = nav.plugin_directory
	local heading: {heiko.Piece} = {ui.style(ui.text("Plugins"), {text = "heading"})}
	if directory.can_write then
		table.insert(heading, ui.style(ui.button("Write a plugin", bind({kind = "write"}), "write"), {variant = "secondary", icon = "plus"}))
	end
	local source: heiko.VirtualSource = {
		key = KEY,
		count = directory.count,
		revision = directory.revision,
		row_height = 56,
		locate = function(_) return directory.anchor_index end,
		read_rows = function(start, length)
			local rows: {heiko.VirtualRow} = {}
			for index = start, start + length - 1 do
				local entry = directory.rows[index - directory.start + 1]
				table.insert(rows, {id = entry.id, content = row(entry.id, entry.item, bind)})
			end
			return {revision = directory.revision, rows = rows}
		end,
	}
	local content = ui.with_header(ui.style(ui.row(heading), {justify = "between", align = "center", spacing = "normal"}), ui.virtual_list(source, viewport))
	return if releases then ui.split(content, releases, 480) else content
end

return table.freeze({render = render})
