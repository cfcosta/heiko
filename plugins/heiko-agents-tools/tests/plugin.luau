local heiko = require("heiko")
local t = heiko.test

-- An agent's repository is a project of that one repository, under an
-- id heiko gave it: never its name.
local AGENT = "p-5c1e09d2"

t.case("declares agent repo_kinds and uses.agents", function()
	local plugin = t.load()
	t.equal(plugin.repo_kinds, { "agent" })
	t.equal(plugin.uses.agents, true)
	local count = 0
	for _ in pairs(plugin.tools) do
		count += 1
	end
	t.equal(count, 7)
end)

t.case("notify, ask, pending_asks, and agent_send bridge through cmd.agents", function()
	local existing = nil
	local run = t.run({
		project = AGENT,
		run_repos = { { id = "triage", name = "triage" } },
		repo_kind = "agent",
		agents = {
			hops_of = function()
				return { hops = 3 }
			end,
			asked = function()
				return { id = existing }
			end,
			ask = function()
				existing = "ask-7"
				return { id = "ask-7" }
			end,
			waiting = function()
				return {
					{ id = "ask-7", text = "Ship it?", choices = { "yes", "no" } },
					{ id = "n-1", text = "Build green." },
				}
			end,
		},
	})
	run:start({ input = "[message · inbox · m1]" })
	t.equal(run:tool("notify", { text = "All clear." }), "Left for the person.")
	t.equal(
		run:tool("ask", { question = "Ship it?", choices = { "yes", "no" } }),
		"Asked. The answer comes as an event `ask · answer · ask-7`."
	)
	t.equal(
		run:tool("ask", { question = "Ship it?", choices = { "yes", "no" } }),
		"You asked this already (ask-7); it still waits for the person. Their answer comes as an event `ask · answer · ask-7`."
	)
	t.equal(
		run:tool("pending_asks", {}),
		"- ask-7 · question · Ship it? (choices: yes / no)\n- n-1 · note · Build green."
	)
	t.equal(run:tool("agent_send", { to = "digest", text = "ping" }), "Sent to digest.")
	local send_call = run.agents[#run.agents]
	t.equal(send_call.method, "send")
	t.equal(send_call.args.hops, 3)
end)

t.case("agent_send fails closed when hops_of errors during start", function()
	local run = t.run({
		project = AGENT,
		run_repos = { { id = "triage", name = "triage" } },
		repo_kind = "agent",
		agents = {
			hops_of = function()
				error("no active plugin fills heiko.agent-policy", 0)
			end,
		},
	})
	run:start({ input = "hello" })
	local ok, why = pcall(run.tool, run, "agent_send", { to = "digest", text = "hi" })
	t.equal(ok, false)
	t.equal(string.find(tostring(why), "heiko.agent-policy", 1, true) ~= nil, true)
end)

t.case("schedule, scheduled, and unschedule format local times", function()
	local replaced = false
	local items = {}
	local run = t.run({
		project = AGENT,
		run_repos = { { id = "triage", name = "triage" } },
		repo_kind = "agent",
		agents = {
			schedule = function(args)
				local was = replaced
				replaced = true
				items = {
					{
						name = args.plan.name,
						label = "once",
						next_local = "2026-10-12 09:30",
						note = args.plan.note,
					},
				}
				return {
					replaced = was,
					name = args.plan.name,
					label = "once",
					next_local = "2026-10-12 09:30",
				}
			end,
			scheduled = function()
				return {
					now_local = "2026-10-12 08:00",
					max_scheduled = 100,
					items = items,
				}
			end,
			unschedule = function()
				local had = #items > 0
				items = {}
				return { removed = had }
			end,
		},
	})
	t.equal(run:tool("scheduled", {}), "It is 2026-10-12 08:00. Nothing is scheduled.")
	t.equal(
		run:tool("schedule", { name = "recheck", note = "Line one\nLine two", ["in"] = "90m" }),
		"Scheduled `recheck`: once, next 2026-10-12 09:30. It comes as an event `recheck · scheduled`."
	)
	t.equal(
		run:tool("scheduled", {}),
		"It is 2026-10-12 08:00. 1 of the 100 you may have:\n- recheck · once · next 2026-10-12 09:30 · Line one"
	)
	t.equal(run:tool("unschedule", { name = "recheck" }), "Cancelled `recheck`.")
	t.equal(run:tool("unschedule", { name = "recheck" }), "Nothing is scheduled as `recheck`.")
end)
