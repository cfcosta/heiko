--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")

local function render(view_arg: any, window: any, _nav: heiko.Navigation): heiko.Piece?
	local view = if window and window.state and window.state.review_open ~= nil
		then window.state.review_open
		else view_arg
	if view.state == "unavailable" then
		return nil
	end
	return kit.async_action({
		phase = view.state,
		pending_phase = "opening",
		done_phase = "opened",
		pending_text = "Opening pull request...",
		done_text = kit.non_empty(view.outcome) or "Opened pull request",
		failed_text = "Open failed",
		error = view.error,
		can_trigger = view.can_open == true,
		can_retry = view.can_retry == true,
		button_label = view.label,
		button_action = {
			kind = "review_open",
			run = view.run,
			proposal_version = view.proposal_version,
		},
		button_key = "ship-open",
		button_variant = "primary",
	})
end

return table.freeze({ render = render })
