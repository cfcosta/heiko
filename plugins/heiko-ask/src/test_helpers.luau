-- Shared test fixtures and run-stepping helpers for `plugins/heiko-ask/tests/`.
-- Pure Luau with no top-level `heiko.test` access so non-test plugin loaders
-- can also load `src/` cleanly.

local H = {}

-- One question, as the boards and `docs` fixture ask it.
function H.lone(multi)
	return {
		questions = {
			{
				question = "hooks.rs and plugins.md disagree on two hooks. Which should the reference follow?",
				header = "Hooks",
				multi_select = multi,
				options = {
					{ label = "hooks.rs", description = "What the code does." },
					{ label = "plugins.md", description = "What the docs promised." },
				},
			},
		},
	}
end

-- A `{ "key", { key = k } }` action step for `H.step_run`.
function H.key_step(k)
	return { "key", { key = k } }
end

-- Starts a run, opens an `ask` tool call with `asked`, and replays `steps`
-- (each `{ action, args }`). Returns `(run, pending)`.
function H.step_run(t, asked, steps, opts)
	opts = opts or {}
	local run = t.run({ id = opts.id or "r1", live = opts.live ~= false })
	local pending = run:begin_tool("ask", asked, opts.call or "c1")
	for _, step in ipairs(steps or {}) do
		run:action(step[1], step[2])
	end
	return run, pending
end

return H
