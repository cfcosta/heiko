--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render_field_row(
	name: string,
	value: string,
	set_by: string?,
	compact: boolean
): heiko.Piece
	if compact then
		local items: { heiko.Piece } = {
			ui.style(ui.text(name), { text = "caption" }),
			ui.text(value),
		}
		if set_by and set_by ~= "" then
			table.insert(items, ui.style(ui.text(set_by), { text = "caption" }))
		end
		return ui.style(ui.stack(items), { spacing = "none" })
	end
	local parts: { heiko.Piece } = {
		ui.style(ui.text(name), { text = "caption" }),
		ui.text(value),
	}
	if set_by and set_by ~= "" then
		table.insert(parts, ui.style(ui.text(set_by), { text = "caption" }))
	end
	return ui.style(ui.row(parts), { spacing = "small" })
end

local function render(
	view: heiko.PlanScreen,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local compact = window.viewport.width < 720

	local header_items: { heiko.Piece } = {
		ui.style(ui.text("Plan"), { text = "caption" }),
	}
	if view.found then
		table.insert(header_items, ui.style(ui.text(view.title), { text = "heading" }))
		local meta_parts: { heiko.Piece } = {
			ui.style(ui.text(view.status), { text = "caption" }),
		}
		if view.model ~= "" then
			table.insert(meta_parts, ui.style(ui.text(view.model), { text = "caption" }))
		end
		table.insert(meta_parts, ui.style(ui.text(string.format("Turn %d", view.turn)), { text = "caption" }))
		if compact then
			table.insert(header_items, ui.style(ui.stack(meta_parts), { spacing = "none" }))
		else
			table.insert(header_items, ui.style(ui.row(meta_parts), { spacing = "small" }))
		end
	end
	local header = ui.style(ui.stack(header_items), { spacing = "small" })

	local body_items: { heiko.Piece } = {}

	if not view.found then
		table.insert(
			body_items,
			ui.style(ui.text("No plan available for this run."), { tone = "neutral" })
		)
	else
		if #view.plugin_fields > 0 then
			local plugin_items: { heiko.Piece } = {}
			for _, field in view.plugin_fields do
				table.insert(plugin_items, render_field_row(field.name, field.value, nil, compact))
			end
			table.insert(body_items, ui.style(ui.stack(plugin_items), { spacing = "small" }))
		end

		if view.has_plugin_steps then
			local plugin_steps = children["native/plan-plugin-steps"]
			if plugin_steps then
				table.insert(body_items, plugin_steps)
			end
		end

		if #view.plan_fields > 0 then
			local plan_items: { heiko.Piece } = {
				ui.style(ui.text("Run plan"), { text = "caption" }),
			}
			for _, field in view.plan_fields do
				table.insert(plan_items, render_field_row(field.name, field.value, field.set_by, compact))
			end
			table.insert(body_items, ui.style(ui.stack(plan_items), { spacing = "small" }))
		end

		if #view.steps > 0 then
			local step_items: { heiko.Piece } = {
				ui.style(ui.text("Steps & messages"), { text = "caption" }),
			}
			for _, step in view.steps do
				table.insert(
					step_items,
					ui.style(
						ui.stack({
							ui.style(ui.text(step.kind), { text = "caption" }),
							ui.text(step.summary),
						}),
						{ spacing = "none" }
					)
				)
			end
			table.insert(body_items, ui.style(ui.stack(step_items), { spacing = "small" }))
		elseif #view.plan_fields == 0 and #view.plugin_fields == 0 and not view.has_plugin_steps then
			table.insert(
				body_items,
				ui.style(ui.text("No plan steps recorded yet."), { tone = "neutral" })
			)
		end
	end

	local action_buttons: { heiko.Piece } = {}
	local approval = view.approval
	if view.found and approval and approval.enabled then
		table.insert(
			action_buttons,
			ui.button(
				approval.label,
				nav.plan_screen({
					kind = "approve",
					run = view.run,
					plan_version = approval.version,
				}),
				"plan-approve-btn"
			)
		)
	end
	table.insert(
		action_buttons,
		ui.button(
			"Back to run",
			nav.plan_screen({
				kind = "back_to_run",
				run = view.run,
			}),
			"plan-back-run-btn"
		)
	)
	if compact then
		table.insert(body_items, ui.style(ui.stack(action_buttons), { spacing = "small" }))
	else
		table.insert(body_items, ui.style(ui.row(action_buttons), { spacing = "small" }))
	end

	return ui.with_header(header, ui.style(ui.stack(body_items), { spacing = "normal" }))
end

return table.freeze({ render = render })
