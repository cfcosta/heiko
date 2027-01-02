local heiko = require("heiko")
local t = heiko.test

local function agent_run(agents)
	return t.run({ owner_name = "triage", inbox = true, agents = agents })
end

t.case("program_guide points to the GitHub grant list and PR example", function()
	local guide = agent_run({}):tool("program_guide", {}).guide
	t.contains(guide, "tools.agent_repositories({}).github")
	t.contains(guide, 'tools.skill_example({name="heiko-agents",example="pr-checks"})')
end)

t.case("poll notices trim before counting characters and preserve the key", function()
	local trigger = {
		every = "15m",
		poll = { app = "customers" },
		notify = function(text)
			return { key = " today ", text = text }
		end,
	}
	local agent = { triggers = { followup = trigger } }
	local function notice(text)
		return heiko._poll_notice(agent, "followup", text)
	end
	local limit = string.rep("é", 4000)
	t.equal(notice("\n\u{3000}" .. limit .. "\t "), { key = " today ", text = limit })
	for _, invalid in { " \t\n", limit .. "x", "\255", false } do
		local ok, why = pcall(notice, invalid)
		t.equal(ok, false)
		t.contains(tostring(why), "nonblank text")
	end
end)

t.case("notify, ask, pending_asks, and agent_send bridge through cmd.agents", function()
	local run = agent_run({
		ask = function()
			return { id = "ask-7" }
		end,
		waiting = function()
			return {
				{ id = "ask-7", kind = "choices", text = "Ship it?", choices = { "yes", "no" } },
				{ id = "n-1", kind = "note", text = "Build green." },
				{ id = "q-2", kind = "free_text", text = "What next?" },
				{ id = "r-3", kind = "reminder", text = "Stretch." },
			}
		end,
	})
	t.equal(run:tool("notify", { text = "All clear." }), "Left for the person.")
	t.equal(
		run:tool("ask", { question = "Ship it?", choices = { "yes", "no" } }),
		"Asked. The answer comes as an event `ask · answer · ask-7`."
	)
	local asked = run.agents[#run.agents]
	t.equal(asked.method, "ask")
	t.equal(asked.args.choices, { "yes", "no" })
	t.equal(
		run:tool("pending_asks", {}),
		"- ask-7 · question · Ship it? (choices: yes / no)\n- n-1 · note · Build green.\n- q-2 · question · What next?\n- r-3 · reminder · Stretch."
	)
	t.equal(run:tool("agent_send", { to = "digest", text = "ping" }), "Sent to digest.")
	local send_call = run.agents[#run.agents]
	t.equal(send_call.method, "send")
	t.equal(send_call.args, { to = "digest", text = "ping" })
end)

t.case("agent_send surfaces the host chain limit", function()
	local run = agent_run({
		send = function()
			error("chain limit reached", 0)
		end,
	})
	local ok, why = pcall(run.tool, run, "agent_send", { to = "digest", text = "hi" })
	t.equal(ok, false)
	t.contains(tostring(why), "chain limit reached")
end)

t.case("schedule, scheduled, and unschedule format local times", function()
	local replaced = false
	local items = {}
	local run = agent_run({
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
	})
	t.equal(run:tool("scheduled", {}), "It is 2026-10-12 08:00. No timers are scheduled. Check program_read for polls.")
	t.equal(
		run:tool("schedule", { name = "recheck", action = "wake", note = "Line one\nLine two", ["in"] = "90m" }),
		"Scheduled `recheck`: once, next 2026-10-12 09:30. It comes as an event `recheck · scheduled`."
	)
	t.equal(
		run:tool("scheduled", {}),
		"It is 2026-10-12 08:00. 1 of the 100 you may have:\n- recheck · once · next 2026-10-12 09:30 · Line one"
	)
	t.equal(run:tool("unschedule", { name = "recheck" }), "Cancelled `recheck`.")
	t.equal(run:tool("unschedule", { name = "recheck" }), "Nothing is scheduled as `recheck`.")
end)

t.case("requesting one repository leaves a pending request without starting work", function()
	local run = agent_run({
		request_repository = function(args)
			t.equal(args, { repo = "acme/api" })
			return { id = "request-7" }
		end,
		waiting = function()
			return { { id = "request-7", kind = "repository", request = { repo = "acme/api" }, text = "Allow local access?" } }
		end,
	})
	t.equal(run:tool("agent_request_repository", { repo = "acme/api" }), { id = "request-7" })
	t.equal(run.agents, { { method = "request_repository", args = { repo = "acme/api" } } })
	t.equal(run:tool("pending_asks", {}), "- request-7 · repository acme/api · Allow local access?")
end)

t.case("only an Inbox tool can request repository access", function()
	for _, spec in { { owner_name = "triage" }, { inbox = true, checkout = { name = "api" } } } do
		local run = t.run(spec)
		local ok, why = pcall(run.tool, run, "agent_request_repository", { repo = "acme/api" })
		t.equal(ok, false)
		t.contains(tostring(why), "Inbox")
		t.equal(#run.agents, 0)
	end
end)

t.case("a checkout uses the granted repository ID and returns the host's change", function()
	local run = agent_run({
		repositories = function(args)
			t.equal(args, {})
			return { repositories = { { id = "repo-a", name = "api", publish = false, merge = false } }, github = {} }
		end,
		change = function(args)
			t.equal(args, { issue = "is-abc1", repository = "repo-a" })
			return { run = "run-change", issue = args.issue, repository = args.repository }
		end,
	})
	local access = run:tool("agent_repositories", {})
	t.equal(json.encode(access.github), "[]")
	local repo = access.repositories[1]
	t.equal(repo, { id = "repo-a", name = "api", publish = false, merge = false })
	local change = run:tool("agent_change", { issue = "is-abc1", repository = repo.id })
	t.equal(change, { run = "run-change", issue = "is-abc1", repository = "repo-a" })
end)

t.case("GitHub reads use the granted name even without a local checkout", function()
	local item = { repo = "team/api", number = 42 }
	local pull = {
		repo = item.repo, number = item.number, state = "open", head_sha = "abc",
		mergeable = json.null, review = "pending", checks = "running",
	}
	local issue = {
		repo = item.repo, number = item.number, state = "open", title = "Fix login",
		body = "Login fails.", url = "https://github.com/team/api/issues/42",
	}
	local run = agent_run({
		repositories = function()
			return { repositories = {}, github = { item.repo } }
		end,
		github = function(args)
			if args.repo ~= item.repo then error("GitHub read not granted", 0) end
			t.equal(args, { repo = item.repo, number = item.number, kind = args.kind })
			return if args.kind == "pull" then pull elseif args.kind == "issue" then issue else nil
		end,
	})
	local access = run:tool("agent_repositories", {})
	t.equal(json.encode(access.repositories), "[]")
	t.equal(access.github, { item.repo })
	t.equal(run:tool("github_pull", item), pull)
	t.equal(run:tool("github_issue", item), issue)
	local ok, why = pcall(run.tool, run, "github_issue", { repo = "team/web", number = 42 })
	t.equal(ok, false)
	t.contains(tostring(why), "GitHub read not granted")
end)

t.case("GitHub writes bind the local issue, prepared proposal and exact reviewed head", function()
	local issue = "is-abc1"
	local checkout = { id = "repo-a", name = "api", repo = "team/api", publish = true, merge = true }
	local prepared = {
		proposal = "32847871-aa92-43fa-84e6-2ff3eca73f24", repo = checkout.repo,
		title = "Fix login", body = "Reject expired tokens.", base = "main", revision = "local-1",
	}
	local opened = {
		repo = checkout.repo, number = 42, head_sha = string.rep("a", 40),
		url = "https://github.com/team/api/pull/42", state = "open",
	}
	local run = agent_run({
		repositories = function() return { repositories = { checkout }, github = {} } end,
		pull = function(args)
			t.equal(args.repo, checkout.repo)
			t.equal(args.issue, issue)
			local action = args.action
			if action.kind == "prepare" then
				t.equal(action, { kind = "prepare" })
				return prepared
			elseif action.kind == "open" then
				t.equal(action, { kind = "open", proposal = prepared.proposal })
				return opened
			end
			if action.head_sha ~= opened.head_sha then error("Head changed", 0) end
			t.equal(action, { kind = "merge", number = opened.number, head_sha = opened.head_sha })
			local merged = table.clone(opened)
			merged.state = "merged"
			return merged
		end,
	})
	local access = run:tool("agent_repositories", {})
	t.equal(access.repositories[1], checkout)
	t.equal(json.encode(access.github), "[]")
	local repo = access.repositories[1].repo
	local draft = run:tool("github_prepare_pull", { issue = issue, repo = repo })
	t.equal(draft, prepared)
	local pr = run:tool("github_open_pull", { issue = issue, repo = repo, proposal = draft.proposal })
	t.equal(pr, opened)
	local merge = { issue = issue, repo = repo, number = pr.number, head_sha = string.rep("b", 40) }
	local ok, why = pcall(run.tool, run, "github_merge_pull", merge)
	t.equal(ok, false)
	t.contains(tostring(why), "Head changed")
	merge.head_sha = pr.head_sha
	t.equal(run:tool("github_merge_pull", merge).state, "merged")
	t.equal(#run.agents, 5)
end)

t.case("agent_change reports a refused checkout without starting other work", function()
	local run = agent_run({
		change = function()
			error("Issue is blocked", 0)
		end,
	})
	local ok, why = pcall(run.tool, run, "agent_change", { issue = "is-abc1", repository = "repo-a" })
	t.equal(ok, false)
	t.contains(tostring(why), "Issue is blocked")
	t.equal(#run.agents, 1)
end)

t.case("a handoff sends the explicit brief and reads the host receipt", function()
	local brief = { title = "Fix login", criteria = { "Reject expired tokens" } }
	local run = agent_run({
		peers = function()
			return { { name = "ui", purpose = "Design the client" } }
		end,
		handoff = function(args)
			t.equal(args, { to = "ui", key = "login-42", brief = brief })
			return { recipient = "agent-id", status = { kind = "queued" } }
		end,
		reply = function(args)
			t.equal(args, { request = { sender = "owner", key = "login-42" }, summary = "Fixed" })
			return { submitted = true }
		end,
		receipt = function(args)
			t.equal(args, { key = "login-42" })
			return { recipient = "agent-id", status = { kind = "filed", issue = "is-abc1" } }
		end,
	})
	local peer = run:tool("agent_peers", {})[1]
	t.equal(peer.purpose, "Design the client")
	local sent = run:tool("agent_handoff", { to = peer.name, key = "login-42", brief = brief })
	t.equal(sent.status.kind, "queued")
	local received = run:tool("agent_receipt", { key = "login-42" })
	t.equal(received.recipient, sent.recipient)
	t.equal(received.status, { kind = "filed", issue = "is-abc1" })
	local request = { sender = "owner", key = "login-42" }
	local sent = run:tool("agent_reply", { request = request, summary = "Fixed" })
	t.equal(sent.submitted, true)
	t.contains(sent.next, "issue_propose")
end)

t.case("save_skill writes one private procedure with quoted frontmatter", function()
	local r = t.run({ owner_name = "milo", roots = { skills = "/home/agent/skills" } })
	local args = { name = "check-2", description = 'Check: "invoices"\n---', instructions = "Read totals." }
	local path = "/home/agent/skills/check-2/SKILL.md"
	t.contains(r:tool("save_skill", args), path)
	t.equal(r.files[path], '---\nname: "check-2"\ndescription: "Check: \\"invoices\\" ---"\n---\n\nRead totals.\n')
	for _, name in { "", "../escape", "/tmp", "-bad", "bad-", "BAD", string.rep("a", 65) } do
		args.name = name
		t.equal(pcall(r.tool, r, "save_skill", args), false)
	end
	args.name = "check-2"
	args.instructions = "   "
	t.equal(pcall(r.tool, r, "save_skill", args), false)
end)

t.case("only the host supplies the report subject and the review receipt", function()
	local report = { kind = "candidate", summary = "One line", evidence = { "Added report.txt" } }
	local run = t.run({
		owner_name = "triage", checkout = { name = "api" },
		agents = { report = function(args)
			t.equal(args, report)
			return { status = "submitted" }
		end },
	})
	t.equal(run:tool("agent_report", report).status, "submitted")
	local issue = "is-abc1"
	local receipt = "6a811bdf-b6e5-4496-8b22-9834fcbd7d87"
	local decision = { kind = "accept", findings = { "Diff has one added line" }, answer = "Report ready" }
	local inbox = agent_run({
		change_status = function(args)
			t.equal(args, { issue = issue })
			return {
				issue = issue, repository = "api", run = "worker", brief = { title = "Write report" },
				outcomes = { "Write report" }, progress = { status = "review", receipt = receipt },
			}
		end,
		review_change = function(args)
			t.equal(args, { issue = issue, receipt = receipt, decision = decision })
			return { status = "accepted" }
		end,
	})
	local work = inbox:tool("agent_change_status", { issue = issue })
	t.equal(inbox:tool("agent_review_change", {
		issue = issue, receipt = work.progress.receipt, decision = decision,
	}).status, "accepted")
end)

t.case("each session is told what it can start and who leads", function()
	local team = { { name = "ceo", purpose = "Leads" }, { name = "atlas", purpose = "Data" } }
	local function told(spec)
		spec.agents = { peers = spec.peers or team }
		return t.run(spec):start({ input = "work" }).instructions
	end
	local chat = told({ owner_name = "triage", inbox = true })
	local app = told({ owner_name = "triage", app = true })
	local lead = told({ owner_name = "ceo", inbox = true, peers = { team[2] } })
	local alone = told({ owner_name = "triage", inbox = true, peers = array({}) })
	local change = told({ owner_name = "triage", checkout = { name = "site" } })
	t.contains(chat, "`ceo` leads the team")
	t.contains(chat, "starts from this chat")
	t.contains(app, "cannot start here")
	t.contains(lead, "You lead the team")
	t.equal(string.find(alone, "ceo", 1, true), nil)
	t.contains(change, "tools.agent_report")
	for _, text in ipairs({ chat, app, lead, alone, change }) do
		for _, gone in ipairs({ "Inbox", "New run" }) do
			t.equal(string.find(text, gone, 1, true), nil, gone)
		end
	end
end)
