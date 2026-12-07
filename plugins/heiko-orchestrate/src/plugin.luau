-- heiko-orchestrate: tells a run to lead its work through
-- sub-agents (ADR 0031) and fills `heiko.sub-agent-policy` with concurrency
-- limits, `spawn` wording, and the templates of what comes back.
--
-- The orchestration prompt goes in the first message (`context`), not in
-- `instructions`, so main, side chats, and sub-agents share byte-identical
-- instructions and read each other's prompt cache (ADR 0022).
local heiko = require("heiko")

local ORCHESTRATE = "Sub-agent mechanics (`spawn`): each sub-agent runs "
	.. "asynchronously in its own isolated snapshot of your committed workspace "
	.. "(up to 8 at once). Forked sub-agents inherit this conversation and "
	.. "reuse your prompt cache when kept on your model; `fresh = true` starts "
	.. "clean from `task` alone; `land = false` keeps candidate commits beside "
	.. "yours instead of landing on top. Give each `spawn` a 3-6 word goal "
	.. "`title`, end your turn while active sub-agents work, and reserve "
	.. "`spawn` for substantial or parallel tasks."

local POLICY = {
	max_running = 8,
	only_main_spawns = "A sub-agent starts no sub-agents of its own; do this work here, and say in your answer what is left for the run that started you.",
	report_end = "This message is from heiko, not the person: "
		.. "your sub-agents came back. Review what landed against the request, "
		.. "resolve any conflicts, commit when ready, and either finish "
		.. "directly or spawn any remaining independent work.",
	spawn_description_template = "Start an asynchronous sub-agent on an "
		.. "isolated copy of your committed workspace ({commit_first}; up to "
		.. "{max_running} concurrent). Reserve for substantial or parallel "
		.. "work rather than trivial lookups or small edits. Always pass a 3-6 "
		.. "word goal `title`. By default it forks this conversation and reuses "
		.. "your prompt cache on the same model (switching `model` misses the "
		.. "cache); `fresh = true` starts from `task` alone; `land = false` "
		.. "keeps commits beside yours for comparison instead of landing them "
		.. "on top when finished.",
	title_description = "Short 3-6 word title for this sub-agent's chat in "
		.. "the sidebar and crew tray (e.g. 'Audit cache isolation'). Describe "
		.. "the goal, not instructions like 'Do not edit files'.",
	task_description = "What the sub-agent does. It sees this conversation, "
		.. "so name the task and what sets it apart from the others you spawn; "
		.. "a fresh one sees only this, so write it in full.",
	fresh_description = "Start it without this conversation: it sees only "
		.. "`task`, so it judges without your leanings, as a reviewer or a "
		.. "judge should. False if left out.",
	land_description_template = "Whether its commits land on yours. False "
		.. "keeps them beside yours instead: {kept}. True if left out.",
	model_description = "The model it runs on; yours if left out.",
	effort_description = "Its reasoning effort; yours if left out.",
	unread_note_header = "The person also wrote to it after its last turn, "
		.. "so it never read this. Its work is yours now: take it as written to you.",
	forwarded_header_template = "This message is from heiko, not the person: "
		.. "the person wrote to sub-agent `{title}` ({run}) after its last turn, "
		.. "so it never read this. Its work is yours now: take it as written to you.",
	finished_template = "Sub-agent `{title}` ({run}) finished.{meter}\n\n{answer}\n\n{note}{unread}",
	failed_template = "Sub-agent `{title}` ({run}) came back with nothing to land: {failed}.{meter}{unread}",
}

return heiko.plugin({
	fills = { "heiko.sub-agent-policy" },
	sub_agent_policy = POLICY,

	-- Every run but a sub-agent leads its work, forks too (ADR 0076). A
	-- fork carries its parent's note in the conversation it forks, so it
	-- is told once; sub-agents do not nest.
	start = function(_, model, env)
		if env.run.kind == "sub_agent" or model.orchestrated then
			return nil
		end
		model.orchestrated = true
		return heiko.start({ context = { ORCHESTRATE } })
	end,

	rewritten = function(info, model)
		if info.drops_conversation then
			model.orchestrated = nil
		end
	end,
})
