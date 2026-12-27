-- The host only asks about a nonempty inbox eligible for a model turn.
-- Plugins choose the batch window and the delay after a rejected start.
local function decide(input: { now: number, oldest: number, window_secs: number })
	if input.now - input.oldest < input.window_secs then
		return { kind = "wait" }
	end
	return { kind = "send", retry_secs = 30 }
end

return { decide = decide }
