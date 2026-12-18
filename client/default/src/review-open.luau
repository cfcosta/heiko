--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render(
	view_arg: any,
	window: any,
	_nav: heiko.Navigation
): heiko.Piece?
	local view = if window and window.state and window.state.review_open ~= nil
		then window.state.review_open
		else view_arg
	if view.state == "unavailable" then
		return nil
	end

	local items: { heiko.Piece } = {}

	if view.state == "opening" then
		table.insert(
			items,
			ui.style(ui.text("Opening pull request..."), { text = "caption", tone = "info" })
		)
	elseif view.state == "opened" then
		local outcome = if type(view.outcome) == "string" and #view.outcome > 0
			then view.outcome
			else "Opened pull request"
		table.insert(
			items,
			ui.style(ui.text(outcome), { text = "caption", tone = "good" })
		)
	elseif view.state == "failed" then
		table.insert(
			items,
			ui.style(ui.text("Open failed"), { text = "caption", tone = "bad" })
		)
		if type(view.error) == "string" and #view.error > 0 then
			table.insert(items, ui.style(ui.text(view.error), { tone = "bad" }))
		end
		if view.can_open and view.can_retry then
			table.insert(
				items,
				ui.style(
					ui.button(
						view.label,
						{
							kind = "review_open",
							run = view.run,
							proposal_version = view.proposal_version,
						},
						"ship-open"
					),
					{ variant = "primary" }
				)
			)
		end
	elseif view.state == "ready" and view.can_open then
		table.insert(
			items,
			ui.style(
				ui.button(
					view.label,
					{
						kind = "review_open",
						run = view.run,
						proposal_version = view.proposal_version,
					},
					"ship-open"
				),
				{ variant = "primary" }
			)
		)
	end

	if #items == 0 then
		return nil
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

return table.freeze({ render = render })
