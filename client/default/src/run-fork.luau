--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function checkpoint_for_turn(
	fork: heiko.RunFork?,
	item_id: string,
	turn: number
): heiko.TurnCheckpoint?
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

local function render_checkpoint(checkpoint: heiko.TurnCheckpoint, nav: heiko.Navigation): heiko.Piece
	local turn_key = tostring(checkpoint.turn)
	local fork_control: heiko.Piece
	if checkpoint.can_fork then
		fork_control = ui.style(
			ui.button(
				checkpoint.label,
				nav.run_fork({ kind = "fork_at", item = checkpoint.id, turn = checkpoint.turn }),
				"fork-turn-" .. turn_key
			),
			{ accessible_name = "Fork from turn " .. turn_key }
		)
	else
		fork_control = {
			piece = "row",
			key = "fork-turn-" .. turn_key,
			children = {
				ui.style(ui.text(checkpoint.label), { text = "caption" }),
			},
		}
	end

	return ui.style(
		{
			piece = "row",
			key = "turn-checkpoint-" .. turn_key,
			children = {
				ui.style(ui.text("Turn " .. turn_key .. " ended"), { text = "caption" }),
				fork_control,
			},
		},
		{ spacing = "small" }
	)
end

local function render_failure(failure: heiko.FailedForkBanner, nav: heiko.Navigation): heiko.Piece
	local detail: { heiko.Piece } = {
		ui.style(ui.text("Could not fork the run"), { text = "body", tone = "bad" }),
		ui.style(ui.text(failure.error), { text = "caption" }),
	}
	if failure.prompt ~= "" then
		table.insert(detail, ui.style(ui.text(failure.prompt), { text = "caption" }))
	end

	local controls: { heiko.Piece } = {
		ui.button("Retry", nav.run_fork({ kind = "retry", request = failure.request }), "fork-retry-btn"),
	}
	if failure.can_edit then
		table.insert(
			controls,
			ui.button("Edit draft", nav.run_fork({ kind = "edit_draft", request = failure.request }), "fork-edit-btn")
		)
	end
	table.insert(
		controls,
		ui.button("Dismiss", nav.run_fork({ kind = "dismiss", request = failure.request }), "fork-dismiss-btn")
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

local function render_checkpoints(fork: heiko.RunFork, nav: heiko.Navigation): { heiko.Piece }
	local items: { heiko.Piece } = {}
	for _, checkpoint in fork.checkpoints do
		table.insert(items, render_checkpoint(checkpoint, nav))
	end
	return items
end

local function render(fork: heiko.RunFork, nav: heiko.Navigation): heiko.Piece?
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
