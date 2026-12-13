--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function initials(name: string): string
	local first = utf8.offset(name, 2)
	return if first then string.sub(name, 1, first - 1) else name
end

local function render(window: heiko.Window, nav: heiko.Navigation, name_field: heiko.Piece, create_only: boolean?): (heiko.Piece, heiko.Overlay)
	local picker = assert(window.project_picker)
	local projects: {heiko.Piece} = {}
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
				table.insert(projects, 1, target)
			else
				table.insert(projects, target)
			end
		end
	end
	table.insert(projects, ui.style(ui.button("+", nav.open_overlay("project-create"), "project-create-open"), {
		accessible_name = "Add project",
	}))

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
	return ui.row(projects), ui.overlay({
		id = "project-create",
		anchor = "project-create-open",
		label = "New project",
		kind = if window.sidebar then "popover" else "sheet",
		content = ui.stack(content),
	})
end

return table.freeze({render = render})
