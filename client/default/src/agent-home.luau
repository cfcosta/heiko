--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local team = require("./agent-team")
local ui = heiko.ui

type Routine = {
	kind: string,
	label: string,
	error: boolean?,
}

export type View = {
	token: string,
	name: string,
	purpose: string,
	pending: boolean?,
	can_suggest: boolean?,
	status: string?,
	status_label: string?,
	broken_error: string?,
	routines: { Routine }?,
}

local function render_routines(view: View, routines: { Routine }, compact: boolean): heiko.Piece
	local items: { heiko.Piece } = {
		kit.between({
			kit.heading("Routines"),
			kit.button(
				"See all",
				{ kind = "agent_workspace_wakes", token = view.token },
				"agent-home-wakes",
				"ghost"
			),
		}, "small", "center"),
	}
	for _, routine in routines do
		local errored = routine.error == true
		local kind_tone: kit.Tone = if errored then "bad" else "info"
		local label_tone: kit.Tone = if errored then "bad" else "neutral"
		local kind_piece = kit.mono(routine.kind, kind_tone)
		local label_piece = kit.body(routine.label, label_tone)
		if compact then
			table.insert(items, kit.stack({ kind_piece, label_piece }, "none"))
		else
			table.insert(items, kit.row({ kind_piece, label_piece }, "small", "center"))
		end
	end
	return kit.stack(items, "small")
end

local function render(view: View, apps: heiko.Piece?, window: heiko.Window): heiko.Piece
	local compact = window.viewport.width < 720
	local sections: { heiko.Piece } = {}

	local title_piece: heiko.Piece = kit.title(view.name)
	local status_label = kit.non_empty(view.status_label)
	if status_label ~= nil then
		local hot = view.status == "at_cap" or view.status == "broken"
		title_piece = kit.row({ title_piece, ui.badge(status_label, hot) }, "small", "center")
	end

	local identity: { heiko.Piece } = { title_piece }
	local purpose = kit.non_empty(view.purpose)
	if purpose ~= nil then
		table.insert(identity, kit.body(purpose))
	end
	local broken = kit.non_empty(view.broken_error)
	if broken ~= nil then
		table.insert(identity, kit.caption(broken, "bad"))
	end
	table.insert(sections, kit.stack(identity, "small"))

	local suggest_disabled = view.pending == true or not view.can_suggest
	if apps ~= nil then
		table.insert(sections, apps)
	else
		local empty_items: { heiko.Piece } = {
			kit.heading("No apps yet"),
			kit.body(
				"Ask "
					.. view.name
					.. " to build a workspace app — like a live dashboard, tracker, or control panel."
			),
		}
		if team.width(window) > 0 then
			table.insert(
				empty_items,
				ui.style(
					ui.button(
						"Build an app",
						{ kind = "agent_suggest_app", token = view.token },
						"agent-home-suggest-app"
					),
					{ variant = "primary", disabled = suggest_disabled }
				)
			)
		end
		table.insert(sections, kit.card(empty_items, "normal"))
	end

	local routines = view.routines
	local has_routines = routines ~= nil and #routines > 0
	if routines ~= nil and #routines > 0 then
		table.insert(sections, render_routines(view, routines, compact))
	end

	local actions: { heiko.Piece } = {}
	if team.width(window) > 0 and not has_routines then
		table.insert(
			actions,
			ui.style(
				ui.button(
					"Set a routine",
					{ kind = "agent_suggest_routine", token = view.token },
					"agent-home-suggest-routine"
				),
				{ variant = "secondary", disabled = suggest_disabled }
			)
		)
	end
	table.insert(
		actions,
		kit.button("View issues", { kind = "phone_tab", tab = "issues" }, "agent-home-issues", "ghost")
	)
	if #actions == 1 then
		table.insert(sections, actions[1])
	elseif compact then
		table.insert(sections, kit.stack(actions, "small"))
	else
		table.insert(sections, kit.row(actions, "small", "center"))
	end

	return ui.style(ui.stack(sections), { spacing = "large", max_width = 640 })
end

return table.freeze({ render = render })
