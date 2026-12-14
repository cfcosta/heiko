--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render_launch_row(
	launch: heiko.NewRunLaunchRow,
	revision: string,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local is_failed = launch.status.kind == "failed"
	local state_word = if is_failed then "Not started" else "Starting…"
	local state_tone: "bad" | "neutral" = if is_failed then "bad" else "neutral"

	local head_parts: { heiko.Piece } = {
		ui.text(launch.headline),
		ui.style(ui.text(state_word), { text = "caption", tone = state_tone }),
	}
	if launch.model ~= "" then
		table.insert(head_parts, ui.style(ui.text(launch.model), { text = "caption" }))
	end
	local head = if compact
		then ui.style(ui.stack(head_parts), { spacing = "none" })
		else ui.style(ui.row(head_parts), { spacing = "small" })

	local items: { heiko.Piece } = { head }

	if launch.status.kind == "failed" then
		if launch.status.reason ~= "" then
			table.insert(items, ui.style(ui.text(launch.status.reason), { text = "caption", tone = "bad" }))
		end
		local actions: { heiko.Piece } = {
			ui.button(
				"Retry",
				nav.new_run({
					kind = "retry_launch",
					request = launch.request,
					revision = revision,
				}),
				"launch-retry-" .. launch.request
			),
			ui.button(
				"Edit",
				nav.new_run({
					kind = "edit_launch",
					request = launch.request,
					revision = revision,
				}),
				"launch-edit-" .. launch.request
			),
			ui.button(
				"Dismiss",
				nav.new_run({
					kind = "dismiss_launch",
					request = launch.request,
					revision = revision,
				}),
				"launch-dismiss-" .. launch.request
			),
		}
		if compact then
			table.insert(items, ui.style(ui.stack(actions), { spacing = "small" }))
		else
			table.insert(items, ui.style(ui.row(actions), { spacing = "small" }))
		end
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render_recent_row(
	recent: heiko.NewRunRecentRow,
	revision: string,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local open_btn = ui.style(
		ui.button(
			recent.title,
			nav.new_run({
				kind = "open_recent_run",
				run = recent.run,
				revision = revision,
			}),
			"recent-run-" .. recent.run
		),
		{ variant = "ghost" }
	)
	local meta = ui.style(ui.text(recent.status_label), { text = "mono" })
	if compact then
		return ui.style(ui.stack({ open_btn, meta }), { spacing = "none", surface = "inset" })
	end
	return ui.style(ui.row({ open_btn, meta }), { justify = "between", align = "center", spacing = "small", surface = "inset" })
end

local function render(
	view: heiko.NewRun,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local compact = window.viewport.width < 720

	local top_parts: { heiko.Piece } = {}
	if view.project ~= "" then
		table.insert(top_parts, ui.style(ui.text(view.project), { text = "caption" }))
		table.insert(top_parts, ui.style(ui.text("/"), { text = "caption" }))
	end
	table.insert(top_parts, ui.style(ui.text("New run"), { text = "body" }))
	local header = ui.style(ui.row(top_parts), { align = "center", spacing = "small" })

	local body_items: { heiko.Piece } = {
		ui.style(ui.text(view.headline), { text = "title" }),
	}

	if view.has_composer_slot then
		local composer = children["composer"] or children["native/new-run-composer"]
		if composer ~= nil then
			table.insert(body_items, composer)
		end
	end

	if view.plan_first_offered then
		local plan_label = if view.plan_first_enabled then "Plan first: On" else "Plan first: Off"
		table.insert(
			body_items,
			ui.style(
				ui.button(
					plan_label,
					nav.new_run({
						kind = "toggle_plan_first",
						enabled = not view.plan_first_enabled,
						revision = view.revision,
					}),
					"new-run-plan-first"
				),
				{ selected = view.plan_first_enabled, variant = "secondary" }
			)
		)
	end

	if #view.launches > 0 then
		local launch_items: { heiko.Piece } = {}
		for _, launch in view.launches do
			table.insert(launch_items, render_launch_row(launch, view.revision, compact, nav))
		end
		table.insert(body_items, ui.style(ui.stack(launch_items), { spacing = "small" }))
	end

	if #view.recent_runs > 0 then
		local recent_rows: { heiko.Piece } = {}
		for _, recent in view.recent_runs do
			table.insert(recent_rows, render_recent_row(recent, view.revision, compact, nav))
		end
		table.insert(
			body_items,
			ui.style(
				ui.stack({
					ui.style(ui.text("Ready to pick up"), { text = "caption" }),
					ui.style(ui.stack(recent_rows), { surface = "card", spacing = "none" }),
				}),
				{ spacing = "small" }
			)
		)
	end

	local main_column = ui.style(ui.stack(body_items), { max_width = 680, spacing = "normal" })
	return ui.with_header(header, ui.style(ui.stack({ main_column }), { spacing = "none" }))
end

return table.freeze({ render = render })
