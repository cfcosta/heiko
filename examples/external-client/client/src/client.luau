--!strict
local heiko = require("heiko")
local helper = require("helper")
local ui = heiko.ui
local tasks = heiko.services.tasks

local shortcuts: { heiko.Shortcut } = {
	{ chord = "mod+shift+k", control = "open-checklist" },
}

local function render_root(
	window: heiko.Window,
	navigation: heiko.Navigation,
	body: heiko.Piece,
	children: heiko.RootChildren
): heiko.Piece
	local bar_items: { heiko.Piece } = {
		ui.style(ui.text(helper.root_banner()), { text = "heading" }),
		ui.button("Back", navigation.back(), "external-back"),
	}

	for _, run in window.navigation.runs do
		table.insert(
			bar_items,
			ui.style(
				ui.button(run.title, navigation.run(run.id), "external-run-" .. run.id),
				{ selected = run.selected }
			)
		)
	end

	for _, page in window.project_pages do
		local key = if page.address.page == "tasks"
			then "open-checklist"
			else "external-page-" .. page.address.page
		table.insert(
			bar_items,
			ui.button(
				page.title,
				navigation.go({ route = "plugin", address = page.address }),
				key
			)
		)
	end

	local top_bar = ui.style(ui.row(bar_items), { spacing = "small" })

	local main: heiko.Piece
	if children.page then
		main = children.page
	elseif window.run_chrome then
		local chrome = window.run_chrome
		local header_items: { heiko.Piece } = {
			ui.style(ui.text(chrome.title), { text = "heading" }),
		}
		for _, slot in window.slots do
			if slot.point == "run_status" then
				local child = children[slot.name]
				if child then
					table.insert(header_items, child)
				end
			end
		end
		local run_header: heiko.Piece = {
			piece = "stack",
			key = "external-run-header",
			children = header_items,
		}
		main = ui.with_header(run_header, body)
	else
		main = body
	end

	return ui.with_header(top_bar, main)
end

local function render_composer(props: heiko.ComposerProps, base: heiko.ComposerBase): heiko.Piece | heiko.ComposerBase
	if props.compact then
		return base
	end
	return ui.style(
		ui.stack({
			ui.style(ui.text(helper.composer_hint()), { text = "caption" }),
			base,
		}),
		{ spacing = "small" }
	)
end

local function render_status(run: heiko.RunStatusProps): heiko.StatusLine?
	return ui.status_line(helper.status_label(), run.issue or "Active")
end

return ui.contributions({
	ui.root({
		id = "window",
		shortcuts = shortcuts,
		render = render_root,
	}),
	ui.project_page({
		id = "tasks",
		title = "Checklist",
		body = tasks.list():each(function(task: index<heiko.ServiceRows, "tasks">)
			if task.done then
				return ui.text("Completed " .. task.title)
			end
			return ui.button("Finish " .. task.title, tasks.finish(task))
		end),
	}),
	ui.run_status({
		id = "checklist-status",
		render = render_status,
	}),
	ui.replace.composer({
		id = "composer",
		render = render_composer,
	}),
})
