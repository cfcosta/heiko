--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function initials(name: string): string
	if #name == 0 then
		return "P"
	end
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
			local letter = initials(project.name)
			if selected then
				selected_btn = ui.style(ui.button(project.name, nav.project(project.id), "select:" .. project.id), {
					accessible_name = project.name,
					selected = true,
					mark = "project:" .. letter,
					variant = "ghost",
				})
			else
				table.insert(
					others,
					ui.style(ui.button(letter, nav.project(project.id), "select:" .. project.id), {
						accessible_name = project.name,
						selected = false,
						variant = "chip",
					})
				)
			end
		end
	end
	local add_btn = ui.style(ui.button("+", nav.open_overlay("project-create"), "project-create-open"), {
		accessible_name = "Add project",
		variant = "chip",
	})
	local header_row: {heiko.Piece} = {}
	if selected_btn then
		table.insert(header_row, selected_btn)
	end
	for _, other in others do
		table.insert(header_row, other)
	end
	table.insert(header_row, add_btn)
	local trigger: heiko.Piece = ui.style(ui.row(header_row), {spacing = "small"})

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
	table.insert(content, ui.style(ui.row({
		ui.style(ui.button("Cancel", nav.project_picker("cancel"), "project-cancel"), {
			disabled = picker.phase == "saving",
			variant = "ghost",
		}),
		ui.style(ui.button("Create project", nav.project_picker("submit"), "project-submit"), {
			disabled = not picker.valid_name or picker.phase == "saving" or picker.phase == "offline",
			variant = "primary",
		}),
	}), {justify = "end"}))
	return trigger, ui.overlay({
		id = "project-create",
		anchor = "project-create-open",
		label = "New project",
		kind = if (((window :: any).state and (window :: any).state.sidebar) or window.sidebar) then "popover" else "sheet",
		content = ui.stack(content),
	})
end

return table.freeze({render = render})
