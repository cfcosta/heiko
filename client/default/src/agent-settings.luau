--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

type Field = "model" | "effort" | "daily_cap" | "window_secs" | "repositories" | "github"
type Choice = { id: string, label: string, active: boolean }
type Row = { field: Field, label: string, caption: string, choices: { Choice } }
type Creation = { pending: true }
	| { pending: nil, error: string?, options_open: boolean, servers: { { name: string, granted: boolean } } }
type View = {
	title: string,
	rows: { Row },
	folder: string?,
	folder_error: string?,
	creation: Creation?,
}

local function render_choice(field: Field, choice: Choice): heiko.Piece
	local caption = if choice.active then "✓ " .. choice.label else choice.label
	return ui.style(
		ui.button(
			caption,
			{ kind = "agent_settings_select", choice_id = choice.id },
			"agent-settings-" .. field .. "-" .. choice.id
		),
		{ selected = choice.active, accessible_name = caption }
	)
end

local function render_choices(row: Row): heiko.Piece
	if row.field == "github" and #row.choices == 0 then
		return kit.button("Manage repositories", kit.dispatch({ kind = "navigate", route = "repositories" }), "agent-github-repos", "secondary")
	end
	local buttons: { heiko.Piece } = {}
	for _, choice in row.choices do
		table.insert(buttons, render_choice(row.field, choice))
	end

	if row.field == "model" or row.field == "repositories" or row.field == "github" then
		return kit.stack(buttons, "small")
	end
	return kit.row(buttons, "small")
end

local function render_row(row: Row): heiko.Piece
	if row.field == "repositories" or row.field == "github" then
		return kit.stack({
			kit.body(row.label),
			kit.caption(row.caption, "neutral"),
			render_choices(row),
		}, "small")
	end
	return kit.stack({
		kit.body(row.label),
		render_choices(row),
		kit.caption(row.caption, "neutral"),
	}, "small")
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
		table.insert(items, kit.body("Give your agent a role and a private workspace for chats, tasks and apps."))
		table.insert(items, kit.body("Name"))
		table.insert(items, assert(children["native/new-agent-name"]))
		table.insert(items, kit.caption("Use lowercase letters, numbers or dashes. Leave blank for a name based on the role."))
		table.insert(items, kit.body("Role"))
		table.insert(items, assert(children["native/new-agent-purpose"]))
		if creation.error then
			table.insert(items, kit.caption(creation.error, "bad"))
		end
		table.insert(
			items,
			kit.button(if creation.error then "Try again" else "Create agent", { kind = "agent_create" }, "agent-create", "primary")
		)
		table.insert(items, kit.caption("You’ll send your first request in the workspace."))
		table.insert(items, kit.button(
			if creation.options_open then "Hide options" else "Model, limits and connections",
			{ kind = "agent_creation_options" }, "agent-options", "ghost"
		))
		if not creation.options_open then
			return ui.with_header(kit.heading(data.title), ui.style(ui.stack(items), { spacing = "normal", max_width = 600 }))
		end
		local servers = creation.servers
		if #servers > 0 then
			table.insert(items, kit.body("Connections"))
			table.insert(items, kit.caption("Choose which services this agent can use."))
			for _, server in servers do
				local caption = if server.granted then "✓ " .. server.name else server.name
				table.insert(
					items,
					ui.style(
						ui.button(
							caption,
							{ kind = "agent_server_toggle", name = server.name },
							"agent-server-" .. server.name
						),
						{ selected = server.granted, accessible_name = caption }
					)
				)
			end
		end
	end
	for _, row in data.rows do
		table.insert(items, render_row(row))
	end
	return ui.with_header(kit.heading(data.title), kit.stack(items, "normal"))
end

return table.freeze({ render = render })
