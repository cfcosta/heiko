--!strict

local heiko = require("heiko")
local ui = heiko.ui

local add_messages: { [string]: string } = {
	choosing = "Choosing a folder…",
	adding = "Adding local repository…",
	added = "Local repository added",
	destination_gone = "The destination project is no longer listed.",
	access_revoked = "Folder access is no longer available.",
	chooser_failed = "Could not open the folder chooser.",
	import_failed = "Could not add local folder.",
}

local function caption(text: string): heiko.Piece
	return ui.style(ui.text(text), {text = "caption"})
end

local function repository_list(page: heiko.RepositoryRows, window: heiko.Window, nav: heiko.Navigation): heiko.Piece
	local selected = page.selected
	local selected_id = if selected then selected.id else ""
	local source: heiko.VirtualSource = {
		key = "repository-rows",
		count = page.count,
		revision = page.revision,
		row_height = 60,
		locate = function(_) return page.anchor_index end,
		read_rows = function(start, length)
			local rows: {heiko.VirtualRow} = {}
			for index = start, start + length - 1 do
				local repo = page.rows[index - page.start + 1]
				local reviews = if repo.open_prs == 0 then "No open pull requests"
					elseif repo.open_prs == 1 then "1 open pull request"
					else tostring(repo.open_prs) .. " open pull requests"
				local status = repo.pending or repo.error or reviews
				local open = nav.repository_rows({kind = "toggle", repository = repo.id})
				local label = ui.style(
					ui.button(repo.name, open, "open"),
					{selected = selected_id == repo.id, icon = "repo"}
				)
				local row = ui.style(ui.stack({label, caption(repo.branch .. " · " .. status)}), {spacing = "none"})
				table.insert(rows, {id = repo.id, content = row})
			end
			return {revision = page.revision, rows = rows}
		end,
	}
	return if page.count == 0 then ui.text("No repositories.") else ui.virtual_list(source, window.virtual_lists[source.key])
end

local function destination_list(repo: heiko.RepositoryRow, page: heiko.RepositoryDestinations, window: heiko.Window, nav: heiko.Navigation): heiko.Piece
	local source: heiko.VirtualSource = {
		key = "repository-destinations",
		count = page.count,
		revision = page.revision,
		row_height = 48,
		locate = function(_) return page.anchor_index end,
		read_rows = function(start, length)
			local rows: {heiko.VirtualRow} = {}
			for index = start, start + length - 1 do
				local project = page.projects[index - page.start + 1]
				if repo.pending then
					table.insert(rows, {id = project.id, content = caption(project.name)})
				else
					local action = nav.repository_rows({kind = "move", repository = repo.id, project = project.id})
					table.insert(rows, {id = project.id, content = ui.button("Move to " .. project.name, action, "move")})
				end
			end
			return {revision = page.revision, rows = rows}
		end,
	}
	return if page.count == 0 then ui.text("No other projects are available.") else ui.virtual_list(source, window.virtual_lists[source.key])
end

local function render_header(window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local title = ui.style(ui.text("Repositories"), {text = "heading"})
	local destination = window.repository_add
	if destination then
		local actions: {heiko.Piece} = {
			caption(if destination.project then "Adding to " .. destination.project else "New project"),
		}
		if destination.can_choose_folder then
			local folder = nav.repository_add({kind = "choose_folder"})
			table.insert(actions, ui.style(ui.button("Add local folder", folder, "folder"), {variant = "ghost"}))
		end
		local clone = nav.repository_add({kind = "clone"})
		table.insert(actions, ui.style(ui.button("Add a repository", clone, "clone"), {variant = "secondary", icon = "plus"}))
		local bar = ui.style(
			ui.row({title, ui.style(ui.row(actions), {spacing = "small"})}),
			{justify = "between", spacing = "normal"}
		)
		local status = destination.status
		if status then
			local failed = status ~= "choosing" and status ~= "adding" and status ~= "added"
			local tone: "neutral" | "good" | "bad" = if failed then "bad" elseif status == "added" then "good" else "neutral"
			local text = add_messages[status] or status
			return ui.style(
				ui.stack({bar, ui.style(ui.text(text), {text = "caption", tone = tone})}),
				{spacing = "small"}
			)
		end
		return bar
	end
	local native_add = children["native/repository-add"]
	if native_add then
		return ui.style(ui.row({title, native_add}), {justify = "between", spacing = "normal"})
	end
	return ui.style(ui.row({title}), {justify = "between"})
end

local function render(page: heiko.RepositoryRows, window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local head = render_header(window, nav, children)
	local repo = page.selected
	local destinations = page.destinations
	if repo and destinations then
		local back = ui.style(
			ui.button("Back to repositories", nav.repository_rows({kind = "close_picker", repository = repo.id}), "back"),
			{variant = "ghost", icon = "back"}
		)
		local picker_head = ui.style(
			ui.row({ui.style(ui.text("Move " .. repo.name .. " to a project"), {text = "heading"}), back}),
			{justify = "between", spacing = "normal"}
		)
		return ui.with_header(picker_head, destination_list(repo, destinations, window, nav))
	end
	local body = repository_list(page, window, nav)
	if repo then
		local details = {
			ui.style(ui.text(repo.name), {text = "heading"}),
			caption("Branch: " .. repo.branch),
			caption("Project: " .. repo.project),
		}
		if repo.error then
			table.insert(details, ui.style(ui.text(repo.error), {text = "caption", tone = "bad"}))
		end
		if repo.pending then
			table.insert(details, caption(repo.pending))
		else
			local actions = {
				ui.style(ui.button("Update", nav.repository_rows({kind = "update", repository = repo.id}), "update"), {variant = "secondary"}),
			}
			if page.can_move then
				table.insert(
					actions,
					ui.style(ui.button("Move to project", nav.repository_rows({kind = "open_picker", repository = repo.id}), "open-picker"), {variant = "secondary"})
				)
			end
			table.insert(actions, ui.style(ui.button("Remove", nav.repository_rows({kind = "remove", repository = repo.id}), "remove"), {variant = "danger"}))
			table.insert(details, ui.style(ui.row(actions), {spacing = "small"}))
		end
		body = ui.with_footer(body, ui.style(ui.stack(details), {spacing = "small"}))
	end
	return ui.with_header(head, body)
end

return table.freeze({render = render})
