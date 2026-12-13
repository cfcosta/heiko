local heiko = require("heiko")
local ui = heiko.ui
local KEY = "setup-repositories"

local function render(repos: heiko.SetupRepositories, viewport: heiko.VirtualViewport?, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local header: {heiko.Piece} = {
		ui.style(ui.text(repos.title), {text = "heading"}),
	}
	local name = children["native/setup-project-name"]
	if repos.show_project_name and name then
		table.insert(header, name)
	end
	local filter = children["native/setup-repository-filter"]
	if filter then table.insert(header, filter) end
	if repos.total_repositories > 0 or repos.state.kind == "ready" then
		table.insert(header, ui.style(ui.text(string.format("%d of %d", repos.selected - repos.unavailable_selected, repos.total_repositories)), {text = "caption"}))
	end
	local state = repos.state
	if state.kind == "loading" then
		table.insert(header, ui.text("Loading repositories from GitHub"))
	elseif state.kind == "failed" then
		table.insert(header, ui.style(ui.text("Could not load repositories: " .. state.message), {tone = "bad"}))
		table.insert(header, ui.button("Try again", nav.setup_repos({kind = "retry"}), "retry"))
	elseif state.kind == "empty" then
		table.insert(header, ui.text("No repositories found."))
		table.insert(header, ui.button("Try again", nav.setup_repos({kind = "retry"}), "retry"))
	end
	local source: heiko.VirtualSource = {
		key = KEY,
		count = repos.count,
		revision = repos.revision,
		row_height = 72,
		locate = function(_) return repos.anchor_index end,
		read_rows = function(start, length)
			local rows: {heiko.VirtualRow} = {}
			for index = start, start + length - 1 do
				local entry = repos.rows[index - repos.start + 1]
				local children: {heiko.Piece} = {
					ui.style(ui.button(entry.name, nav.setup_repos({kind = "toggle", row = entry.id}), "pick"), {selected = entry.selected}),
				}
				local details = if entry.available then entry.description else "Unavailable · previously selected"
				if entry.available and entry.branch ~= "" then
					details = if details ~= "" then details .. " · " .. entry.branch else entry.branch
				end
				if details ~= "" then
					table.insert(children, ui.style(ui.text(details), {text = "caption"}))
				end
				table.insert(rows, {id = entry.id, content = ui.style(ui.stack(children), {spacing = "none"})})
			end
			return {revision = repos.revision, rows = rows}
		end,
	}
	local footer: {heiko.Piece} = {}
	if repos.more then
		table.insert(footer, ui.button(repos.more, nav.setup_repos({kind = "more"}), "more"))
	end
	table.insert(footer, ui.style(ui.button(repos.submit, nav.setup_repos({kind = "submit"}), "clone"), {disabled = not repos.can_submit}))
	if not repos.can_submit and repos.unavailable_selected > 0 then
		table.insert(header, ui.style(ui.text("Review unavailable selections before cloning."), {text = "caption"}))
	elseif not repos.can_submit and repos.show_project_name then
		table.insert(header, ui.style(ui.text("Enter a project name to continue."), {text = "caption"}))
	end
	if repos.can_skip then
		table.insert(footer, ui.button("Skip for now", nav.setup_repos({kind = "skip"}), "skip"))
	end
	local list = if repos.count > 0 then ui.virtual_list(source, viewport) else ui.text("")
	return ui.with_header(ui.style(ui.stack(header), {spacing = "small"}), ui.with_footer(list, ui.style(ui.row(footer), {spacing = "small"})))
end

return table.freeze({render = render})
