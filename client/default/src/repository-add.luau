local heiko = require("heiko")
local ui = heiko.ui

local messages = {
	choosing = "Choosing a folder…",
	adding = "Adding local repository…",
	added = "Local repository added",
	destination_gone = "The destination project is no longer listed.",
	access_revoked = "Folder access is no longer available.",
	chooser_failed = "Could not open the folder chooser.",
	import_failed = "Could not add local folder.",
}

local function render(add: heiko.RepositoryAdd, nav: heiko.Navigation): heiko.Piece
	local clone = nav.repository_add({kind = "clone"})
	local buttons = {ui.button("Add a repository", clone, "clone")}
	if add.can_choose_folder then
		local folder = nav.repository_add({kind = "choose_folder"})
		table.insert(buttons, ui.button("Add local folder", folder, "folder"))
	end
	local destination = add.project
	local pieces = {
		ui.style(ui.text(if destination then "Adding to " .. destination else "New project"), {text = "caption"}),
		ui.row(buttons),
	}
	local status = add.status
	if status then
		local failed = status ~= "choosing" and status ~= "adding" and status ~= "added"
		local tone = if failed then "bad" elseif status == "added" then "good" else "neutral"
		table.insert(pieces, ui.style(ui.text(messages[status]), {text = "caption", tone = tone}))
	end
	return ui.style(ui.stack(pieces), {spacing = "small"})
end

local function render_progress(add: heiko.RepositoryAdd, progress: heiko.RepositoryCloneProgress, window: heiko.Window, nav: heiko.Navigation): heiko.Piece
	local heading = {ui.style(ui.text("Add repositories"), {text = "heading"})}
	if window.setup and window.setup.cancel then
		table.insert(heading, ui.button("Back to repositories", nav.setup({kind = "cancel"}), "setup-cancel"))
	end
	if not progress.destination_available then
		table.insert(heading, ui.style(ui.text(messages.destination_gone), {tone = "bad"}))
	elseif add.project then
		table.insert(heading, ui.style(ui.text("Adding to " .. add.project), {text = "caption"}))
	end
	local source: heiko.VirtualSource = {
		key = "repository-clone-progress",
		count = progress.count,
		revision = progress.revision,
		row_height = 100,
		locate = function(_) return progress.anchor_index end,
		read_rows = function(start, length)
			local rows: {heiko.VirtualRow} = {}
			for index = start, start + length - 1 do
				local clone = progress.rows[index - progress.start + 1]
				local status = if clone.state == "ready" then "Cloned"
					elseif clone.state == "failed" then "Could not clone repository."
					else "Cloning " .. tostring(clone.percent) .. "%"
				local detail = {ui.text(clone.name), ui.style(ui.text(status), {text = "caption"})}
				if progress.destination_available and clone.state == "failed" then
					local retry = nav.repository_add({kind = "retry_clone", row = clone.id})
					table.insert(detail, ui.button("Retry " .. clone.name, retry, "retry"))
				end
				table.insert(rows, {id = clone.id, content = ui.style(ui.stack(detail), {spacing = "none"})})
			end
			return {revision = progress.revision, rows = rows}
		end,
	}
	return ui.with_header(ui.stack(heading), ui.virtual_list(source, window.virtual_lists[source.key]))
end

return table.freeze({render = render, render_progress = render_progress})
