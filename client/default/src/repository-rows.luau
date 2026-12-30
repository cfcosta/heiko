--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

type Status = { kind: "ready" } | { kind: "pending", message: string } | { kind: "failed", message: string }
type Repository = {
	id: string, name: string, status: Status,
}
type RepositoryRows = {
	revision: string, count: number, start: number, rows: { Repository }, selected: Repository?,
}

local add_messages: { [string]: string } = {
	choosing = "Choosing a folder…",
	adding = "Adding local repository…",
	added = "Local repository added",
	access_revoked = "Folder access is no longer available.",
	chooser_failed = "Could not open the folder chooser.",
	import_failed = "Could not add local folder.",
}

local function repository_row(repo: Repository, selected_id: string): heiko.Piece
	local is_selected = selected_id == repo.id
	local open = kit.dispatch({ kind = "repo_row_toggle", repository = repo.id })
	local label = ui.style(
		ui.button(repo.name, open, "open"),
		{ selected = is_selected, icon = "repo", variant = "ghost", grow = true }
	)
	local parts: { heiko.Piece } = { label }
	local status = repo.status
	if status.kind == "pending" then
		table.insert(parts, kit.caption(status.message))
	else
		if status.kind == "failed" then
			table.insert(parts, kit.caption(status.message, "bad"))
		end
		if is_selected then
			table.insert(
				parts,
				kit.button("Update", kit.dispatch({ kind = "repo_row_update", repository = repo.id }), "update", "secondary")
			)
			table.insert(
				parts,
				kit.button("Remove", kit.dispatch({ kind = "repo_row_remove", repository = repo.id }), "remove", "danger")
			)
		end
	end
	return ui.style(ui.row(parts), { spacing = "small", align = "center" })
end

local function repository_list(
	page: RepositoryRows,
	window: heiko.Window
): heiko.Piece
	local selected = page.selected
	local selected_id = if selected then selected.id else ""
	return kit.virtual_list({
		key = "repository-rows",
		count = page.count,
		revision = page.revision,
		row_height = 52,
		start = page.start,
		rows = page.rows,
		id = kit.row_id,
		viewport = window.virtual_lists["repository-rows"],
		empty = "No repositories.",
		render_row = function(repo: Repository)
			return repository_row(repo, selected_id)
		end,
	})
end

local function render_header(window: heiko.Window, compact: boolean): heiko.Piece
	local state = window.state
	local add: { can_choose_folder: boolean, status: string? } = state.repository_add
	local actions: { heiko.Piece } = {}
	if add.can_choose_folder then
		local folder = kit.dispatch({ kind = "repo_add_choose_folder" })
		table.insert(actions, kit.button("Add local folder", folder, "folder", "ghost"))
	end
	local clone = kit.dispatch({ kind = "repo_add_clone" })
	table.insert(actions, kit.button("Add a repository", clone, "clone", "secondary"))
	local status = kit.non_empty(add.status)
	local subtitle: heiko.Piece? = nil
	if status then
		local failed = status ~= "choosing" and status ~= "adding" and status ~= "added"
		local tone: kit.Tone = if failed then "bad" elseif status == "added" then "good" else "neutral"
		subtitle = kit.caption(add_messages[status], tone)
	end
	return kit.page_header({
		title = "Repositories",
		actions = actions,
		subtitle = subtitle,
		compact = compact,
	})
end

local function render(data: RepositoryRows, window: heiko.Window, _nav: heiko.Navigation, _children: heiko.RootChildren): heiko.Piece
	local state = window.state
	local sidebar_open = state.sidebar
	local available = math.max(200, window.viewport.width - (if sidebar_open then 244 else 0))
	local compact = available < 900
	local head = render_header(window, compact)
	local body = repository_list(data, window)
	return ui.with_header(head, body)
end

return table.freeze({ render = render })
