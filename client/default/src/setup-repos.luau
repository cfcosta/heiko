local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")
local KEY = "setup-repositories"

local function render(repos: heiko.SetupRepositories, viewport: heiko.VirtualViewport?, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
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
		table.insert(header, ui.button("Try again", nav.setup_repos({ kind = "retry" }), "retry"))
	elseif state.kind == "empty" then
		table.insert(header, ui.text("No repositories found."))
		table.insert(header, ui.button("Try again", nav.setup_repos({ kind = "retry" }), "retry"))
	end
	local list = kit.virtual_list({
		key = KEY,
		count = repos.count,
		revision = repos.revision,
		row_height = 72,
		start = repos.start,
		rows = repos.rows,
		anchor_index = repos.anchor_index,
		viewport = viewport,
		render_row = function(entry)
			local items: { heiko.Piece } = {
				ui.style(ui.button(entry.name, nav.setup_repos({ kind = "toggle", row = entry.id }), "pick"), { selected = entry.selected }),
			}
			local details = if entry.available then entry.description else "Unavailable · previously selected"
			if entry.available and entry.branch ~= "" then
				details = if details ~= "" then details .. " · " .. entry.branch else entry.branch
			end
			if details ~= "" then
				table.insert(items, kit.caption(details))
			end
			return { id = entry.id, content = kit.stack(items, "none") }
		end,
	})
	local footer: { heiko.Piece } = {}
	if repos.more then
		table.insert(footer, ui.button(repos.more, nav.setup_repos({ kind = "more" }), "more"))
	end
	table.insert(footer, ui.style(ui.button(repos.submit, nav.setup_repos({ kind = "submit" }), "clone"), { disabled = not repos.can_submit }))
	if not repos.can_submit and repos.unavailable_selected > 0 then
		table.insert(header, kit.caption("Review unavailable selections before cloning."))
	elseif not repos.can_submit and repos.show_project_name then
		table.insert(header, kit.caption("Enter a project name to continue."))
	end
	if repos.can_skip then
		table.insert(footer, ui.button("Skip for now", nav.setup_repos({ kind = "skip" }), "skip"))
	end
	return ui.with_header(kit.stack(header, "small"), ui.with_footer(list, kit.row(footer, "small")))
end

return table.freeze({ render = render })
