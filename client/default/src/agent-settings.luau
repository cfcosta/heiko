--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

type Field = "model" | "effort" | "daily_cap" | "window_secs"
type Choice = { id: string, label: string, active: boolean }
type Row = { field: Field, label: string, caption: string, choices: { Choice } }
type Toggle = { id: string, active: boolean }
type Repository = {
	name: string,
	checkout: Toggle,
	github: { remote: string, publish: Toggle, merge: Toggle }?,
}
type Creation = { pending: true }
	| { pending: nil, error: string?, options_open: boolean }
type View = {
	title: string,
	rows: { Row },
	repositories: {
		checkouts: { Repository },
		reads: { { remote: string, toggle: Toggle, issues_write: Toggle, actions_write: Toggle } },
		error: string?,
	}?,
	routines: { token: string, rows: { { kind: string, label: string, error: boolean } } }?,
	folder: string?,
	folder_error: string?,
	creation: Creation?,
}

local function render_choice(field: Field, choice: Choice): heiko.Piece
	local caption = if choice.active then "✓ " .. choice.label else choice.label
	return ui.style(
		ui.button(
			caption,
			kit.dispatch({ kind = "agent_settings_select", choice_id = choice.id }),
			"agent-settings-" .. field .. "-" .. choice.id
		),
		{ selected = choice.active, accessible_name = caption }
	)
end

local function render_choices(row: Row): heiko.Piece
	local buttons: { heiko.Piece } = {}
	for _, choice in row.choices do
		table.insert(buttons, render_choice(row.field, choice))
	end
	if row.field == "model" then
		return kit.stack(buttons, "small")
	end
	return kit.row(buttons, "small")
end

local function render_row(row: Row): heiko.Piece
	return kit.stack({
		kit.body(row.label),
		render_choices(row),
		kit.caption(row.caption, "neutral"),
	}, "small")
end

local function permission(name: string, key: string, toggle: Toggle, title: string, description: string): heiko.Piece
	local state = if toggle.active then "On" else "Off"
	return kit.setting_row({
		title = title,
		description = description,
		control = kit.toggle(
			state,
			toggle.active,
			kit.dispatch({ kind = "agent_settings_select", choice_id = toggle.id }),
			"agent-access-" .. key .. "-" .. toggle.id,
			name .. " · " .. title .. " · " .. state
		),
	})
end

local function render_repository(repo: Repository): heiko.Piece
	local github = repo.github
	local name = if github then github.remote else repo.name
	local items = { kit.body(name) }
	if github and repo.name ~= name then
		table.insert(items, kit.caption("Local name · " .. repo.name))
	end
	table.insert(items, permission(name, "checkout", repo.checkout, "Local changes", "Start changes in this checkout and run commands there as you. Existing sessions keep access."))
	if github then
		table.insert(items, permission(name, "github_publish", github.publish, "Open pull requests", "Push this agent’s own changes and open PRs without asking again."))
		table.insert(items, permission(name, "github_merge", github.merge, "Merge pull requests", "Squash this agent’s own PRs after approval and passing checks."))
	end
	return kit.card(items, "normal")
end

-- What wakes the agent without a message from the person.
local function render_routines(token: string, rows: { { kind: string, label: string, error: boolean } }): heiko.Piece
	local items: { heiko.Piece } = {
		kit.between({
			kit.heading("Routines"),
			kit.button("Triggers and timers", { kind = "agent_settings_wakes", token = token }, "agent-settings-wakes", "ghost"),
		}, "small", "center"),
	}
	for _, row in rows do
		table.insert(items, kit.row({
			kit.mono(row.kind, if row.error then "bad" else "info"),
			kit.body(row.label, if row.error then "bad" else "neutral"),
		}, "small", "center"))
	end
	if #rows == 0 then
		table.insert(items, kit.caption("None yet. Ask the agent in its chat to do something on a schedule or when something happens."))
	end
	return kit.stack(items, "small")
end

local function render(
	data: View,
	_window: heiko.Window,
	_nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local items: { heiko.Piece } = {}
	if data.folder then
		table.insert(items, kit.button(
			"Open workspace folder",
			{ kind = "agent_open_folder", token = data.folder },
			"agent-open-folder",
			"secondary"
		))
		if data.folder_error then
			table.insert(items, kit.caption(data.folder_error, "bad"))
		else
			table.insert(items, kit.caption(
				"Copy workspace contents here with agent.luau at the top level. Ask the agent to test and publish your changes."
			))
		end
	end
	local creation = data.creation
	if creation then
		if creation.pending then
			return ui.with_header(kit.heading(data.title), kit.caption("Creating agent…", "info"))
		end
		table.insert(items, kit.body("Name"))
		table.insert(
			items,
			kit.field("Name", "new-agent-name", {
				input = assert(children["native/new-agent-name"]),
				hint = "Use lowercase letters, numbers or dashes. Leave blank for a name based on the role.",
			})
		)
		table.insert(items, kit.body("Role"))
		table.insert(
			items,
			kit.field("Role", "new-agent-purpose", {
				input = assert(children["native/new-agent-purpose"]),
				error = creation.error,
			})
		)
		table.insert(
			items,
			kit.button(if creation.error then "Try again" else "Create agent", { kind = "agent_create" }, "agent-create", "primary")
		)
		local options_btn = ui.style(
			ui.button(
				if creation.options_open then "Hide options" else "Model and limits",
				{ kind = "agent_creation_options" },
				"agent-options"
			),
			{
				variant = "secondary",
				icon = if creation.options_open then "down" else "chevron",
			}
		)
		table.insert(items, ui.style(ui.row({ options_btn }), { align = "center" }))
		if not creation.options_open then
			return ui.with_header(kit.heading(data.title), ui.style(ui.stack(items), { spacing = "normal", max_width = 600 }))
		end
	end
	for _, row in data.rows do
		table.insert(items, render_row(row))
	end
	local routines = data.routines
	if routines then table.insert(items, render_routines(routines.token, routines.rows)) end
	local access = data.repositories
	if access then
		table.insert(items, kit.heading("GitHub"))
		table.insert(items, kit.caption("Grant per-repository GitHub access without needing a local checkout. Access stays on until you turn it off."))
		table.insert(
			items,
			kit.field("GitHub repository", "agent-github-remote", {
				input = assert(children["native/agent-github-remote"]),
				error = access.error,
			})
		)
		for _, row in access.reads do
			table.insert(
				items,
				kit.card({
					kit.body(row.remote),
					permission(row.remote, "github_read", row.toggle, "Read GitHub", "Read issues, pull requests, reviews, workflows, jobs, logs, and releases."),
					permission(row.remote, "github_issues_write", row.issues_write, "Issues & comments", "Create, edit, label, or close issues, and comment on issues or pull requests."),
					permission(row.remote, "github_actions_write", row.actions_write, "Actions", "Dispatch workflows, rerun jobs, and cancel workflow runs."),
				}, "normal")
			)
		end
		table.insert(items, kit.heading("Repositories"))
		for _, repo in access.checkouts do
			table.insert(items, render_repository(repo))
		end
		table.insert(items, kit.button("Manage repositories", kit.dispatch({ kind = "navigate_route", route = { route = "repositories" } }), "agent-github-repos", "secondary"))
	end
	return ui.with_header(kit.heading(data.title), ui.style(ui.stack(items), { spacing = "normal", max_width = 720 }))
end

return table.freeze({ render = render })
