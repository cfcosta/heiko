--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local function dispatch(payload: { [string]: any }): heiko.Action
	return payload :: any
end

local add_messages: { [string]: string } = {
	choosing = "Choosing a folder…",
	adding = "Adding local repository…",
	added = "Local repository added",
	destination_gone = "The destination project is no longer listed.",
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
	repo: any,
	selected_id: string,
	compact: boolean,
	available: number
): heiko.Piece
	local unpushed: number = repo.unpushed or 0
	local err = kit.non_empty(repo.error)
	local pending = kit.non_empty(repo.pending)
	local status_piece: heiko.Piece? = if err
		then kit.caption(err, "bad")
		elseif pending then kit.caption(pending)
		elseif unpushed > 0 then ui.badge(tostring(unpushed), true)
		elseif repo.open_prs == 1 then kit.caption("1 open PR")
		elseif repo.open_prs > 1 then kit.caption(tostring(repo.open_prs) .. " open PRs")
		else nil
	local open = dispatch({ kind = "repo_row_toggle", repository = repo.id })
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
	page: any,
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
		locate = function(anchor: string): number?
			for i, entry in page.rows do
				if entry.id == anchor then
					return page.start + i - 1
				end
			end
			return nil
		end,
		viewport = window.virtual_lists["repository-rows"],
		empty = "No repositories.",
		render_row = function(repo: any)
			return { id = repo.id, content = repository_row(repo, selected_id, compact, available) }
		end,
	})
end

local function destination_list(repo: any, page: any, window: heiko.Window): heiko.Piece
	return kit.virtual_list({
		key = "repository-destinations",
		count = page.count,
		revision = page.revision,
		row_height = 48,
		start = page.start,
		rows = page.projects,
		locate = function(anchor: string): number?
			for i, project in page.projects do
				if project.id == anchor then
					return page.start + i - 1
				end
			end
			return nil
		end,
		viewport = window.virtual_lists["repository-destinations"],
		empty = ui.text("No other projects are available."),
		render_row = function(project: { id: string, name: string })
			if kit.non_empty(repo.pending) then
				return { id = project.id, content = kit.caption(project.name) }
			end
			local action = dispatch({ kind = "repo_row_move", repository = repo.id, project = project.id })
			return { id = project.id, content = ui.button("Move to " .. project.name, action, "move") }
		end,
	})
end

local function render_header(window: heiko.Window, children: heiko.RootChildren, compact: boolean): heiko.Piece
	local state: any = (window :: any).state
	local destination: any = if state and state.repository_add then state.repository_add else window.repository_add
	if destination then
		local project_name = kit.non_empty(destination.project)
		local target_caption = kit.caption(if project_name then "Adding to " .. project_name else "New project")
		local actions: { heiko.Piece } = {}
		if not compact then
			table.insert(actions, target_caption)
		end
		if destination.can_choose_folder then
			local folder = dispatch({ kind = "repo_add_choose_folder" })
			table.insert(actions, kit.button("Add local folder", folder, "folder", "ghost"))
		end
		local clone = dispatch({ kind = "repo_add_clone" })
		table.insert(actions, ui.style(ui.button("Add a repository", clone, "clone"), { variant = "secondary", icon = "plus" }))

		local subtitle_items: { heiko.Piece } = {}
		if compact then
			table.insert(subtitle_items, target_caption)
		end
		local status = kit.non_empty(destination.status)
		if status then
			local failed = status ~= "choosing" and status ~= "adding" and status ~= "added"
			local tone: kit.Tone = if failed then "bad" elseif status == "added" then "good" else "neutral"
			table.insert(subtitle_items, kit.caption(add_messages[status] or status, tone))
		end
		local subtitle: heiko.Piece? = if #subtitle_items == 1
			then subtitle_items[1]
			elseif #subtitle_items > 1 then kit.stack(subtitle_items, "none")
			else nil

		return kit.page_header({
			title = "Repositories",
			actions = actions,
			subtitle = subtitle,
			compact = compact,
		})
	end
	local native_add = children["native/repository-add"]
	return kit.page_header({
		title = "Repositories",
		actions = if native_add then { native_add } else nil,
		compact = compact,
	})
end

local function render(page: heiko.RepositoryRows, window: heiko.Window, _nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local state: any = (window :: any).state
	local data: any = if state and state.repository_rows then state.repository_rows else page
	local sidebar_open = (state and state.sidebar) or window.sidebar
	local available = math.max(200, window.viewport.width - (if sidebar_open then 244 else 0))
	local compact = available < 900
	local head = render_header(window, children, compact)
	local repo = data.selected
	local destinations = data.destinations
	if repo and destinations then
		local back = ui.style(
			ui.button("Back to repositories", dispatch({ kind = "repo_row_close_picker", repository = repo.id }), "back"),
			{ variant = "ghost", icon = "back" }
		)
		local picker_head = kit.page_header({
			title = "Move " .. repo.name .. " to a project",
			actions = { back },
			compact = compact,
		})
		return ui.with_header(picker_head, destination_list(repo, destinations, window))
	end
	local body = repository_list(data, window, compact, available)
	if not compact then
		body = ui.with_header(table_header(), body)
	end
	if repo then
		local details: { heiko.Piece } = {
			kit.heading(repo.name),
			kit.caption("Branch: " .. repo.branch),
			kit.caption("Project: " .. repo.project),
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
				kit.button("Update", dispatch({ kind = "repo_row_update", repository = repo.id }), "update", "secondary"),
			}
			if data.can_move then
				table.insert(
					actions,
					kit.button("Move to project", dispatch({ kind = "repo_row_open_picker", repository = repo.id }), "open-picker", "secondary")
				)
			end
			table.insert(actions, kit.button("Remove", dispatch({ kind = "repo_row_remove", repository = repo.id }), "remove", "danger"))
			table.insert(details, kit.action_row(actions))
		end
		body = ui.with_footer(body, ui.style(ui.stack(details), { spacing = "small", surface = "panel" }))
	end
	return ui.with_header(head, body)
end

return table.freeze({ render = render })
