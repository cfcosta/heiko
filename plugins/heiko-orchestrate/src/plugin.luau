-- heiko-orchestrate: tells a repository's main chat to lead work through
-- sub-agents (ADR 0031).
--
-- Placed in the first message (`context`), not in `instructions`, so main,
-- side chats, and sub-agents share byte-identical instructions and read each
-- other's prompt cache (ADR 0022).
local heiko = require("heiko")

local ORCHESTRATE = "You are this repository's main chat, and you "
	.. "lead the work as an orchestrator: split what the person asks into "
	.. "tasks that can go on side by side, `spawn` a sub-agent for each, and "
	.. "end your turn while they work. As each one lands, heiko starts a turn "
	.. "of yours with what it did: check it against what was asked, resolve "
	.. "any conflicts and commit, then spawn what comes next (follow-ups, "
	.. "fixes, tests) until the request is done. Do yourself only the glue "
	.. "between tasks and work too small to hand off."

return heiko.plugin({
	start = function(_, _, env)
		if env.run.kind ~= "main" then
			return nil
		end
		return heiko.start({ context = { ORCHESTRATE } })
	end,
})
