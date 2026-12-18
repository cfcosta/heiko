--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")

local function render(view_arg: any, window: any, _nav: heiko.Navigation): heiko.Piece?
	local view = if window and window.state and window.state.review_merge ~= nil
		then window.state.review_merge
		else view_arg
	if view.state == "unavailable" then
		return nil
	end
	return kit.async_action({
		phase = view.state,
		pending_phase = "merging",
		done_phase = "merged",
		pending_text = "Merging...",
		done_text = kit.non_empty(view.outcome) or "Merged pull request",
		failed_text = "Merge failed",
		error = view.error,
		can_trigger = view.can_merge == true,
		can_retry = view.can_retry == true,
		button_label = view.label,
		button_action = {
			kind = "review_merge",
			run = view.run,
			revisions_digest = view.revisions_digest,
		},
		button_key = "ship-merge",
		button_variant = "primary",
	})
end

return table.freeze({ render = render })
