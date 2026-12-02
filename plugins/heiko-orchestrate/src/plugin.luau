-- heiko-orchestrate: tells a repository's main chat to lead work through
-- sub-agents (ADR 0031) and fills `heiko.sub-agent-policy` with concurrency
-- limits, `spawn` wording, and main-chat drain report templates.
--
-- The orchestration prompt goes in the first message (`context`), not in
-- `instructions`, so main, side chats, and sub-agents share byte-identical
-- instructions and read each other's prompt cache (ADR 0022).
local heiko = require("heiko")

local ORCHESTRATE = "You are this repository's main chat, and you "
	.. "lead the work as an orchestrator. Handle simple requests directly "
	.. "yourself — quick questions, reading a few files, status checks, "
	.. "small targeted edits, and coordination. Do not spawn sub-agents for "
	.. "trivial lookups or one-off checks. Delegate substantial work with "
	.. "`spawn`: multi-file implementation or refactoring, deep research, "
	.. "long test or benchmark runs, or independent tasks that genuinely "
	.. "benefit from running side by side. Always give each `spawn` a short "
	.. "3-6 word `title` describing its goal (never instructions like "
	.. "'Do not edit files'). When you spawn sub-agents, end your turn while "
	.. "they work; as each lands, heiko starts a turn of yours with what it "
	.. "did so you can check it against what was asked, resolve any "
	.. "conflicts, commit, and decide what comes next."

local FORKED = "Note: this chat was forked from main — you are no longer "
	.. "the main chat. Do the work directly here; do not call `spawn` "
	.. "(only the main chat can spawn sub-agents)."

local POLICY = {
	max_running = 8,
	only_main_spawns = "Only the main chat starts sub-agents; do this work here or ask the person to start a chat.",
	report_end = "This message is from heiko, not the person: "
		.. "your sub-agents came back. Check what landed against what the person "
		.. "asked, resolve any conflicts and commit, then handle any small "
		.. "follow-up directly or spawn substantial next steps and end your "
		.. "turn while they work. Tell the person in a line or two what landed, "
		.. "what failed, and what you started. When nothing is left to do, say "
		.. "the request is done.",
	spawn_description_template = "Delegate substantial work (multi-file "
		.. "coding, deep research, long test/benchmark runs, or parallel "
		.. "subtasks) to a sub-agent, and go on at once: nothing waits for it. "
		.. "Do not use `spawn` for simple lookups, reading a file, or small "
		.. "edits you can do directly. Always pass a short 3-6 word `title` "
		.. "naming the goal. It forks this conversation, so it knows what you "
		.. "know and `task` can be short; with `fresh` it starts from `task` "
		.. "alone. With `land` false its commits stay beside yours, for "
		.. "candidates you compare before taking one. It works in a chat of its "
		.. "own on a copy of your committed code: {commit_first}. Up to "
		.. "{max_running} run at once; give each its own part, so their changes "
		.. "clash little. Spawn only the substantial tasks that can start now, "
		.. "then end your turn: when one finishes, its commits land on top of "
		.. "yours and heiko starts a turn of yours with what it did. Changes "
		.. "that clash with yours land as conflicts for you to resolve. It runs "
		.. "on your model and effort unless `model` or `effort` say otherwise; "
		.. "another model cannot reuse your prompt cache, so it reads this whole "
		.. "conversation at full price.",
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
	finished_template = "Sub-agent `{title}` ({run}) finished.\n\n{answer}\n\n{note}{unread}",
	failed_template = "Sub-agent `{title}` ({run}) came back with nothing to land: {failed}.{unread}",
}

return heiko.plugin({
	fills = { "heiko.sub-agent-policy" },
	sub_agent_policy = POLICY,

	start = function(_, model, env)
		if env.run.kind == "main" then
			model.from_main = true
			if model.orchestrated then
				return nil
			end
			model.orchestrated = true
			return heiko.start({ context = { ORCHESTRATE } })
		end
		if model.from_main then
			model.from_main = nil
			model.orchestrated = nil
			return heiko.start({ context = { FORKED } })
		end
		return nil
	end,

	rewritten = function(info, model)
		if info.drops_conversation then
			model.orchestrated = nil
		end
	end,
})
