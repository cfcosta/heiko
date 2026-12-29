--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

type Repository = {
	id: string, name: string, branch: string, open_prs: number, runs: { { title: string, status: kit.RunWord } },
	pending: string?, error: string?,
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

local function table_header(): heiko.Piece
	local repo_col = ui.style(ui.row({ kit.caption("Repository") }), { max_width = 220, align = "center" })
	local branch_col = ui.style(ui.row({ kit.caption("Branch") }), { max_width = 110, align = "center" })
	local runs_col = ui.style(ui.row({ kit.caption("Runs working in it") }), { grow = true, align = "center" })
	local pushed_col = ui.style(ui.row({ kit.caption("Not pushed") }), { justify = "end", max_width = 140, align = "center" })
	return ui.style(
		ui.row({ repo_col, branch_col, runs_col, pushed_col }),
		{ surface = "table_head", spacing = "normal", align = "center" }
	)
end

local function repository_row(
	repo: Repository,
	selected_id: string,
	compact: boolean,
	available: number
): heiko.Piece
	local err = kit.non_empty(repo.error)
	local pending = kit.non_empty(repo.pending)
	local status_piece: heiko.Piece? = if err
		then kit.caption(err, "bad")
		elseif pending then kit.caption(pending)
		elseif repo.open_prs == 1 then kit.caption("1 open PR")
		elseif repo.open_prs > 1 then kit.caption(tostring(repo.open_prs) .. " open PRs")
		else nil
	local open = kit.dispatch({ kind = "repo_row_toggle", repository = repo.id })
	local label = ui.style(
		ui.button(repo.name, open, "open"),
		{ selected = selected_id == repo.id, icon = "repo", variant = "ghost" }
	)
	local run_items: { heiko.Piece } = {}
	local runs: { { title: string, status: kit.RunWord } }? = repo.runs
	if runs then
		local max_runs = if compact then 5 else math.clamp(math.floor((available - 470) / 145), 2, 5)
		for i, run in runs do
			if i > max_runs then
				table.insert(run_items, kit.caption("+" .. tostring(#runs - max_runs)))
				break
			end
			table.insert(run_items, ui.style(ui.text(run.title), { text = "body", mark = run.status }))
		end
	end
	if compact then
		local rows: { heiko.Piece } = { label }
		local meta: { heiko.Piece } = {}
		if type(repo.branch) == "string" and #repo.branch > 0 then
			table.insert(meta, kit.mono(repo.branch))
		end
		if status_piece then
			table.insert(meta, status_piece)
		end
		if #meta > 0 then
			table.insert(rows, kit.action_row(meta))
		end
		if #run_items > 0 then
			for _, line in kit.chunk_rows(run_items, 2, "small") do
				table.insert(rows, line)
			end
		end
		return ui.style(ui.stack(rows), { spacing = "none", surface = "inset" })
	end
	local repo_col = ui.style(ui.row({ label }), { max_width = 220, align = "center" })
	local branch_items: { heiko.Piece } = {}
	if type(repo.branch) == "string" and #repo.branch > 0 then
		table.insert(branch_items, kit.mono(repo.branch))
	end
	local branch_col = ui.style(ui.row(branch_items), { max_width = 110, align = "center" })
	local runs_col = ui.style(ui.row(run_items), { grow = true, spacing = "normal", align = "center" })
	local pushed_items: { heiko.Piece } = {}
	if status_piece then
		table.insert(pushed_items, status_piece)
	end
	local pushed_col = ui.style(ui.row(pushed_items), { justify = "end", max_width = 140, align = "center" })
	return ui.style(
		ui.row({ repo_col, branch_col, runs_col, pushed_col }),
		{ surface = "inset", spacing = "normal", align = "center" }
	)
end

local function repository_list(
	page: RepositoryRows,
	window: heiko.Window,
	compact: boolean,
	available: number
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
			return repository_row(repo, selected_id, compact, available)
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

local function render(data: RepositoryRows, window: heiko.Window, _nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local state = window.state
	local sidebar_open = state.sidebar
	local available = math.max(200, window.viewport.width - (if sidebar_open then 244 else 0))
	local compact = available < 900
	local head = render_header(window, compact)
	local repo = data.selected
	local body = repository_list(data, window, compact, available)
	if not compact then
		body = ui.with_header(table_header(), body)
	end
	if repo then
		local details: { heiko.Piece } = {
			kit.heading(repo.name),
			kit.caption("Branch: " .. repo.branch),
		}
		local repo_err = kit.error_banner(repo.error)
		if repo_err then
			table.insert(details, repo_err)
		end
		local pending = kit.non_empty(repo.pending)
		if pending then
			table.insert(details, kit.caption(pending))
		else
			local actions: { heiko.Piece } = {
				kit.button("Update", kit.dispatch({ kind = "repo_row_update", repository = repo.id }), "update", "secondary"),
			}
			table.insert(actions, kit.button("Remove", kit.dispatch({ kind = "repo_row_remove", repository = repo.id }), "remove", "danger"))
			table.insert(details, kit.action_row(actions))
		end
		body = ui.with_footer(body, ui.style(ui.stack(details), { spacing = "small", surface = "panel" }))
	end
	return ui.with_header(head, body)
end

return table.freeze({ render = render })
