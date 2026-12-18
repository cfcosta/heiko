--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function checkpoint_for_turn(
	fork: any?,
	item_id: string,
	turn: number
): any?
	if fork == nil then
		return nil
	end
	for _, checkpoint in fork.checkpoints do
		if checkpoint.id == item_id and checkpoint.turn == turn then
			return checkpoint
		end
	end
	for _, checkpoint in fork.checkpoints do
		if checkpoint.turn == turn then
			return checkpoint
		end
	end
	return nil
end

local function render_checkpoint(checkpoint: any, _nav: heiko.Navigation?, revision: string?): heiko.Piece
	local turn_label = tostring(checkpoint.turn)
	local item_key = if type(checkpoint.id) == "string" and #checkpoint.id > 0
		then checkpoint.id
		else turn_label
	local fork_control: heiko.Piece
	if checkpoint.can_fork then
		fork_control = ui.style(
			ui.button(
				checkpoint.label,
				{
					kind = "run_fork_at",
					item = checkpoint.id,
					turn = checkpoint.turn,
					revision = checkpoint.revision or revision,
				},
				"fork-turn-" .. item_key
			),
			{ accessible_name = "Fork from turn " .. turn_label, variant = "ghost" }
		)
	else
		fork_control = {
			piece = "row",
			key = "fork-turn-" .. item_key,
			children = {
				ui.style(ui.text(checkpoint.label), { text = "caption" }),
			},
		}
	end

	return ui.style(
		{
			piece = "row",
			key = "turn-checkpoint-" .. item_key,
			children = {
				ui.style(ui.text("Turn " .. turn_label .. " ended"), { text = "caption" }),
				fork_control,
			},
		},
		{ spacing = "small" }
	)
end

local function render_failure(failure: any, _nav: heiko.Navigation?): heiko.Piece
	local detail: { heiko.Piece } = {
		ui.style(ui.text("Could not fork the run"), { text = "body", tone = "bad" }),
		ui.style(ui.text(failure.error), { text = "caption" }),
	}
	if type(failure.prompt) == "string" and #failure.prompt > 0 then
		table.insert(detail, ui.style(ui.text(failure.prompt), { text = "caption" }))
	end

	local controls: { heiko.Piece } = {
		ui.button("Retry", { kind = "run_fork_retry", request = failure.request }, "fork-retry-btn"),
	}
	if failure.can_edit then
		table.insert(
			controls,
			ui.button("Edit draft", { kind = "run_fork_edit_draft", request = failure.request }, "fork-edit-btn")
		)
	end
	table.insert(
		controls,
		ui.button("Dismiss", { kind = "run_fork_dismiss", request = failure.request }, "fork-dismiss-btn")
	)
	table.insert(detail, ui.style(ui.row(controls), { spacing = "small" }))

	return ui.style(
		{
			piece = "stack",
			key = "fork-failed-banner",
			children = detail,
		},
		{ spacing = "small" }
	)
end

local function render_checkpoints(fork: any, nav: heiko.Navigation?): { heiko.Piece }
	local items: { heiko.Piece } = {}
	for _, checkpoint in fork.checkpoints do
		table.insert(items, render_checkpoint(checkpoint, nav, fork.revision))
	end
	return items
end

local function render(fork_arg: any, nav: heiko.Navigation?, window: any?): heiko.Piece?
	local fork = if window and window.state and window.state.run_fork ~= nil
		then window.state.run_fork
		else fork_arg
	local items = render_checkpoints(fork, nav)
	if fork.failure ~= nil then
		table.insert(items, render_failure(fork.failure, nav))
	end
	if #items == 0 then
		return nil
	end
	return ui.style(ui.stack(items), { spacing = "small" })
end

return table.freeze({
	checkpoint_for_turn = checkpoint_for_turn,
	render_checkpoint = render_checkpoint,
	render_checkpoints = render_checkpoints,
	render_failure = render_failure,
	render = render,
})
