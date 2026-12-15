--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local function render_field_row(
	name: string,
	value: string,
	set_by: string?,
	compact: boolean
): heiko.Piece
	local items: { heiko.Piece } = { kit.caption(name), ui.text(value) }
	local author = kit.non_empty(set_by)
	if author then
		table.insert(items, kit.caption(author))
	end
	return if compact then kit.stack(items, "none") else kit.row(items, "small")
end

local function render(
	view: heiko.PlanScreen,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local compact = window.viewport.width < 720

	local header_items: { heiko.Piece } = { kit.caption("Plan") }
	if view.found then
		table.insert(header_items, kit.heading(view.title))
		local meta_parts: { heiko.Piece } = { kit.caption(view.status) }
		if view.model ~= "" then
			table.insert(meta_parts, kit.caption(view.model))
		end
		table.insert(meta_parts, kit.caption(string.format("Turn %d", view.turn)))
		table.insert(header_items, if compact then kit.stack(meta_parts, "none") else kit.row(meta_parts, "small"))
	end
	local header = kit.stack(header_items, "small")

	local body_items: { heiko.Piece } = {}
	if not view.found then
		table.insert(body_items, ui.style(ui.text("No plan available for this run."), { tone = "neutral" }))
	else
		if #view.plugin_fields > 0 then
			local plugin_items: { heiko.Piece } = {}
			for _, field in view.plugin_fields do
				table.insert(plugin_items, render_field_row(field.name, field.value, nil, compact))
			end
			table.insert(body_items, kit.stack(plugin_items, "small"))
		end

		if view.has_plugin_steps then
			local plugin_steps = children["native/plan-plugin-steps"]
			if plugin_steps then
				table.insert(body_items, plugin_steps)
			end
		end

		if #view.plan_fields > 0 then
			local plan_items: { heiko.Piece } = { kit.caption("Run plan") }
			for _, field in view.plan_fields do
				table.insert(plan_items, render_field_row(field.name, field.value, field.set_by, compact))
			end
			table.insert(body_items, kit.stack(plan_items, "small"))
		end

		if #view.steps > 0 then
			local step_items: { heiko.Piece } = { kit.caption("Steps & messages") }
			for _, step in view.steps do
				table.insert(step_items, kit.stack({ kit.caption(step.kind), ui.text(step.summary) }, "none"))
			end
			table.insert(body_items, kit.stack(step_items, "small"))
		elseif #view.plan_fields == 0 and #view.plugin_fields == 0 and not view.has_plugin_steps then
			table.insert(body_items, ui.style(ui.text("No plan steps recorded yet."), { tone = "neutral" }))
		end
	end

	local action_buttons: { heiko.Piece } = {}
	local approval = view.approval
	if view.found and approval and approval.enabled then
		table.insert(
			action_buttons,
			ui.button(
				approval.label,
				nav.plan_screen({ kind = "approve", run = view.run, plan_version = approval.version }),
				"plan-approve-btn"
			)
		)
	end
	table.insert(
		action_buttons,
		ui.button("Back to run", nav.plan_screen({ kind = "back_to_run", run = view.run }), "plan-back-run-btn")
	)
	table.insert(body_items, if compact then kit.stack(action_buttons, "small") else kit.row(action_buttons, "small"))

	return ui.with_header(header, kit.stack(body_items, "normal"))
end

return table.freeze({ render = render })
