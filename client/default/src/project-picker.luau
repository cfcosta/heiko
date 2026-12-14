--!strict

local heiko = require("heiko")
local ui = heiko.ui
local direnv_contributions = require("direnv-contributions")

local function initials(name: string): string
	local first = utf8.offset(name, 2)
	local letter = if first then string.sub(name, 1, first - 1) else name
	return string.upper(letter)
end

local function render(window: heiko.Window, nav: heiko.Navigation, name_field: heiko.Piece, create_only: boolean?): (heiko.Piece, heiko.Overlay)
	local picker = assert(window.project_picker)
	local selected_btn: heiko.Piece? = nil
	local others: {heiko.Piece} = {}
	if not create_only then
		local active = window.navigation.project
		for _, project in window.navigation.projects do
			local selected = project.id == active
			local title = if selected then project.name else initials(project.name)
			local target = ui.style(ui.button(title, nav.project(project.id), "select:" .. project.id), {
				accessible_name = project.name,
				selected = selected,
			})
			if selected then
				selected_btn = target
			else
				table.insert(others, target)
			end
		end
	end
	local add_btn = ui.style(ui.button("+", nav.open_overlay("project-create"), "project-create-open"), {
		accessible_name = "Add project",
	})
	local header_row: {heiko.Piece} = {}
	if selected_btn then
		table.insert(header_row, selected_btn)
	end
	table.insert(header_row, add_btn)
	local trigger_items: {heiko.Piece} = {ui.row(header_row)}
	if #others > 0 then
		table.insert(trigger_items, ui.row(others))
	end
	if not create_only and window.direnv_contributions ~= nil then
		local direnv_menu = direnv_contributions.render_project_menu(window.direnv_contributions, nav)
		if direnv_menu ~= nil then
			table.insert(trigger_items, direnv_menu)
		end
	end
	local trigger: heiko.Piece = if #trigger_items > 1
		then ui.style(ui.stack(trigger_items), {spacing = "small"})
		else trigger_items[1]

	local content: {heiko.Piece} = {
		ui.style(ui.text("New project"), {text = "heading"}),
		name_field,
	}
	if picker.phase == "saving" then
		table.insert(content, ui.text("Creating project…"))
	elseif picker.phase == "rejected" then
		table.insert(content, ui.text("Could not create the project. Try again."))
	elseif picker.phase == "offline" then
		table.insert(content, ui.text("Connect to your computer to create a project."))
	end
	table.insert(content, ui.row({
		ui.style(ui.button("Cancel", nav.project_picker("cancel"), "project-cancel"), {
			disabled = picker.phase == "saving",
		}),
		ui.style(ui.button("Create project", nav.project_picker("submit"), "project-submit"), {
			disabled = not picker.valid_name or picker.phase == "saving" or picker.phase == "offline",
		}),
	}))
	return trigger, ui.overlay({
		id = "project-create",
		anchor = "project-create-open",
		label = "New project",
		kind = if window.sidebar then "popover" else "sheet",
		content = ui.stack(content),
	})
end

return table.freeze({render = render})
