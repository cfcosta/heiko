local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")
local KEY = "setup-repositories"

local function dispatch(payload: { [string]: any }): heiko.Action
	return payload :: any
end

local function render(repos: any, viewport: heiko.VirtualViewport?, _nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local header: { heiko.Piece } = { kit.heading(repos.title) }
	local name = children["native/setup-project-name"]
	if repos.show_project_name and name then
		table.insert(header, name)
	end
	local filter = children["native/setup-repository-filter"]
	if filter then table.insert(header, filter) end
	if repos.total_repositories > 0 or repos.state.kind == "ready" then
		table.insert(header, kit.caption(string.format("%d of %d", repos.selected - repos.unavailable_selected, repos.total_repositories)))
	end
	local state = repos.state
	if state.kind == "loading" then
		table.insert(header, ui.text("Loading repositories from GitHub"))
	elseif state.kind == "failed" then
		table.insert(header, ui.style(ui.text("Could not load repositories: " .. state.message), { tone = "bad" }))
		table.insert(header, ui.button("Try again", dispatch({ kind = "setup_repos_retry" }), "retry"))
	elseif state.kind == "empty" then
		table.insert(header, ui.text("No repositories found."))
		table.insert(header, ui.button("Try again", dispatch({ kind = "setup_repos_retry" }), "retry"))
	end
	local list = kit.virtual_list({
		key = KEY,
		count = repos.count,
		revision = repos.revision,
		row_height = 72,
		start = repos.start,
		rows = repos.rows,
		locate = function(anchor: string): number?
			for i, entry in repos.rows do
				if entry.id == anchor then
					return repos.start + i - 1
				end
			end
			return nil
		end,
		viewport = viewport,
		render_row = function(entry: any)
			local items: { heiko.Piece } = {
				ui.style(ui.button(entry.name, dispatch({ kind = "setup_repos_toggle", row = entry.id }), "pick"), { selected = entry.selected }),
			}
			local details = if entry.available then entry.description else "Unavailable · previously selected"
			if entry.available and type(entry.branch) == "string" and #entry.branch > 0 then
				details = if details ~= "" then details .. " · " .. entry.branch else entry.branch
			end
			if details ~= "" then
				table.insert(items, kit.caption(details))
			end
			return { id = entry.id, content = kit.stack(items, "none") }
		end,
	})
	local footer: { heiko.Piece } = {}
	local more_label = kit.non_empty(repos.more)
	if more_label then
		table.insert(footer, ui.style(ui.button(more_label, dispatch({ kind = "setup_repos_more" }), "more"), { variant = "secondary" }))
	end
	table.insert(footer, ui.style(ui.button(repos.submit, dispatch({ kind = "setup_repos_submit" }), "clone"), { disabled = not repos.can_submit, variant = "primary" }))
	if not repos.can_submit and repos.unavailable_selected > 0 then
		table.insert(header, kit.caption("Review unavailable selections before cloning."))
	elseif not repos.can_submit and repos.show_project_name then
		table.insert(header, kit.caption("Enter a project name to continue."))
	end
	if repos.can_skip then
		table.insert(footer, ui.style(ui.button("Skip for now", dispatch({ kind = "setup_repos_skip" }), "skip"), { variant = "ghost" }))
	end
	return ui.with_header(
		ui.style(ui.stack(header), { spacing = "small", max_width = 640 }),
		ui.with_footer(list, ui.style(ui.row(footer), { spacing = "small", max_width = 640 }))
	)
end

return table.freeze({ render = render })
