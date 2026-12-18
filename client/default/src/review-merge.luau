--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render(
	view_arg: any,
	window: any,
	_nav: heiko.Navigation
): heiko.Piece?
	local view = if window and window.state and window.state.review_merge ~= nil
		then window.state.review_merge
		else view_arg
	if view.state == "unavailable" then
		return nil
	end

	local items: { heiko.Piece } = {}

	if view.state == "merging" then
		table.insert(
			items,
			ui.style(ui.text("Merging..."), { text = "caption", tone = "info" })
		)
	elseif view.state == "merged" then
		local outcome = if type(view.outcome) == "string" and #view.outcome > 0
			then view.outcome
			else "Merged pull request"
		table.insert(
			items,
			ui.style(ui.text(outcome), { text = "caption", tone = "good" })
		)
	elseif view.state == "failed" then
		table.insert(
			items,
			ui.style(ui.text("Merge failed"), { text = "caption", tone = "bad" })
		)
		if type(view.error) == "string" and #view.error > 0 then
			table.insert(items, ui.style(ui.text(view.error), { tone = "bad" }))
		end
		if view.can_merge and view.can_retry then
			table.insert(
				items,
				ui.style(
					ui.button(
						view.label,
						{
							kind = "review_merge",
							run = view.run,
							revisions_digest = view.revisions_digest,
						},
						"ship-merge"
					),
					{ variant = "primary" }
				)
			)
		end
	elseif view.state == "ready" and view.can_merge then
		table.insert(
			items,
			ui.style(
				ui.button(
					view.label,
					{
						kind = "review_merge",
						run = view.run,
						revisions_digest = view.revisions_digest,
					},
					"ship-merge"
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
