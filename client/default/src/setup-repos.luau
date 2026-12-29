local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local KEY = "setup-repositories"

type Repository = {
	id: string, name: string, description: string, branch: string,
	selected: boolean, available: boolean,
}
type View = {
	revision: string, count: number, start: number, rows: { Repository },
	total_repositories: number, selected: number, unavailable_selected: number,
	state: { kind: "idle" | "loading" | "empty" | "ready" } | { kind: "failed", message: string },
	title: string, more: string?, submit: string, can_submit: boolean, can_skip: boolean,
}

local function render(repos: View, viewport: heiko.VirtualViewport?, compact: boolean, children: heiko.RootChildren): heiko.Piece
	local header: { heiko.Piece } = { kit.heading(repos.title) }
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
		table.insert(header, ui.button("Try again", kit.dispatch({ kind = "setup_repos_retry" }), "retry"))
	elseif state.kind == "empty" then
		table.insert(header, ui.text("No repositories found."))
		table.insert(header, ui.button("Try again", kit.dispatch({ kind = "setup_repos_retry" }), "retry"))
	end
	local list = kit.virtual_list({
		key = KEY,
		count = repos.count,
		revision = repos.revision,
		row_height = 72,
		start = repos.start,
		rows = repos.rows,
		id = kit.row_id,
		viewport = viewport,
		render_row = function(entry: Repository)
			local items: { heiko.Piece } = {
				ui.style(
					ui.button(entry.name, kit.dispatch({ kind = "setup_repos_toggle", row = entry.id }), "pick"),
					{ variant = "check", selected = entry.selected }
				),
			}
			local details = if entry.available then entry.description else "Unavailable · previously selected"
			if entry.available and type(entry.branch) == "string" and #entry.branch > 0 then
				details = if details ~= "" then details .. " · " .. entry.branch else entry.branch
			end
			if details ~= "" then
				table.insert(items, kit.caption(details))
			end
			return kit.stack(items, "none")
		end,
	})
	local footer: { heiko.Piece } = {}
	local more_label = kit.non_empty(repos.more)
	if more_label then
		table.insert(footer, ui.style(ui.button(more_label, kit.dispatch({ kind = "setup_repos_more" }), "more"), { variant = "secondary" }))
	end
	table.insert(footer, ui.style(ui.button(repos.submit, kit.dispatch({ kind = "setup_repos_submit" }), "clone"), { disabled = not repos.can_submit, variant = "primary" }))
	if not repos.can_submit and repos.unavailable_selected > 0 then
		table.insert(header, kit.caption("Review unavailable selections before cloning."))
	end
	if repos.can_skip then
		table.insert(footer, ui.style(ui.button("Skip for now", kit.dispatch({ kind = "setup_repos_skip" }), "skip"), { variant = "ghost" }))
	end
	return ui.with_header(
		ui.style(ui.stack(header), { spacing = "small", max_width = 640 }),
		ui.with_footer(list, kit.actions(footer, compact, 640))
	)
end

return table.freeze({ render = render })
