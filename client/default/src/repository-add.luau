local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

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
	local clone = nav.repository_add({ kind = "clone" })
	local buttons = { ui.button("Add a repository", clone, "clone") }
	if add.can_choose_folder then
		local folder = nav.repository_add({ kind = "choose_folder" })
		table.insert(buttons, ui.button("Add local folder", folder, "folder"))
	end
	local destination = kit.non_empty(add.project)
	local pieces = {
		kit.caption(if destination then "Adding to " .. destination else "New project"),
		ui.row(buttons),
	}
	local status = kit.non_empty(add.status)
	if status then
		local failed = status ~= "choosing" and status ~= "adding" and status ~= "added"
		local tone: kit.Tone = if failed then "bad" elseif status == "added" then "good" else "neutral"
		table.insert(pieces, kit.caption(messages[status] or status, tone))
	end
	return kit.stack(pieces, "small")
end

local function render_progress(add: heiko.RepositoryAdd, progress: heiko.RepositoryCloneProgress, window: heiko.Window, nav: heiko.Navigation): heiko.Piece
	local heading: { heiko.Piece } = { kit.heading("Add repositories") }
	if window.setup and window.setup.cancel then
		table.insert(heading, ui.button("Back to repositories", nav.setup({ kind = "cancel" }), "setup-cancel"))
	end
	local project = kit.non_empty(add.project)
	if not progress.destination_available then
		table.insert(heading, ui.style(ui.text(messages.destination_gone), { tone = "bad" }))
	elseif project then
		table.insert(heading, kit.caption("Adding to " .. project))
	end
	local list = kit.virtual_list({
		key = "repository-clone-progress",
		count = progress.count,
		revision = progress.revision,
		row_height = 100,
		start = progress.start,
		rows = progress.rows,
		anchor_index = progress.anchor_index,
		viewport = window.virtual_lists["repository-clone-progress"],
		render_row = function(clone: { id: string, name: string, percent: number, state: string })
			local status = if clone.state == "ready" then "Cloned"
				elseif clone.state == "failed" then "Could not clone repository."
				else "Cloning " .. tostring(clone.percent) .. "%"
			local detail: { heiko.Piece } = { ui.text(clone.name), kit.caption(status) }
			if progress.destination_available and clone.state == "failed" then
				local retry = nav.repository_add({ kind = "retry_clone", row = clone.id })
				table.insert(detail, ui.button("Retry " .. clone.name, retry, "retry"))
			end
			return { id = clone.id, content = kit.stack(detail, "none") }
		end,
	})
	return ui.with_header(ui.stack(heading), list)
end

return table.freeze({ render = render, render_progress = render_progress })
