local heiko = require("heiko")
local ui = heiko.ui
local repository_add = require("repository-add")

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
		row_height = 72,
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
				local label = ui.style(ui.button(repo.name, open, "open"), {selected = selected_id == repo.id})
				local row = ui.stack({label, caption(repo.branch .. " · " .. status)})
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

local function render(page: heiko.RepositoryRows, window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local title = ui.style(ui.text("Repositories"), {text = "heading"})
	local destination = window.repository_add
	local add = if destination then repository_add.render(destination, nav) else children["native/repository-add"]
	local head = if add then ui.stack({title, add}) else title
	local repo = page.selected
	local destinations = page.destinations
	if repo and destinations then
		local back = ui.button("Back to repositories", nav.repository_rows({kind = "close_picker", repository = repo.id}), "back")
		return ui.with_header(ui.stack({back, ui.text("Move " .. repo.name .. " to a project")}), destination_list(repo, destinations, window, nav))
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
			local actions = {ui.button("Update", nav.repository_rows({kind = "update", repository = repo.id}), "update")}
			if page.can_move then
				table.insert(actions, ui.button("Move to project", nav.repository_rows({kind = "open_picker", repository = repo.id}), "open-picker"))
			end
			table.insert(actions, ui.style(ui.button("Remove", nav.repository_rows({kind = "remove", repository = repo.id}), "remove"), {tone = "bad"}))
			table.insert(details, ui.row(actions))
		end
		body = ui.with_footer(body, ui.style(ui.stack(details), {spacing = "small"}))
	end
	return ui.with_header(head, body)
end

return table.freeze({render = render})
