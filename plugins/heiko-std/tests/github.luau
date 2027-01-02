-- `heiko.github`: pure helpers, REST/GraphQL/Link pagination, log downloads,
-- and the shared fake GitHub (ADR 0095).
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local gh = heiko.github

t.case("encode and encode_query produce sorted deterministic query strings", function()
	t.equal(gh.encode("a b/c+d"), "a%20b%2Fc%2Bd")
	t.equal(gh.encode_query({ z = "last", a = 1, skip = nil, b = true }), "a=1&b=true&z=last")
	t.equal(gh.encode_query({}), "")
end)

t.case("next_link parses RFC 5988 Link headers", function()
	local header =
		'<https://api.github.com/repos/acme/api/issues?page=2&per_page=50>; rel="next", <https://api.github.com/repos/acme/api/issues?page=5&per_page=50>; rel="last"'
	t.equal(gh.next_link(header), "/repos/acme/api/issues?page=2&per_page=50")
	t.equal(
		gh.next_link('<https://api.github.com/repos/acme/api/issues?page=1>; rel="prev"'),
		nil
	)
	t.equal(gh.next_link(nil), nil)
end)

t.case("parse_ref handles owner/repo#n, repo#n, #n, and GitHub URLs", function()
	t.equal(gh.parse_ref("acme/api#42"), { repo = "acme/api", number = 42 })
	t.equal(gh.parse_ref("api#7"), { repo = "api", number = 7 })
	t.equal(gh.parse_ref("#12", "acme/api"), { repo = "acme/api", number = 12 })
	t.equal(
		gh.parse_ref("https://github.com/acme/api/pull/99"),
		{ repo = "acme/api", number = 99, kind = "pull" }
	)
	t.equal(
		gh.parse_ref("https://github.com/acme/api/issues/17/"),
		{ repo = "acme/api", number = 17, kind = "issue" }
	)
	t.equal(gh.parse_ref("acme/api#0"), nil)
	t.equal(gh.parse_ref("not-a-ref"), nil)
end)

t.property("format_ref and parse_ref round-trip for valid repos and positive numbers", function(draw)
	local owner = draw(g.text({ alphabet = "abcdefghijklmnopqrstuvwxyz0123456789", min = 1, max = 8 }))
	local name = draw(g.text({ alphabet = "abcdefghijklmnopqrstuvwxyz0123456789", min = 1, max = 8 }))
	local number = draw(g.integers({ min = 1, max = 100000 }))
	local repo = owner .. "/" .. name
	local formatted = gh.format_ref(repo, number)
	local parsed = gh.parse_ref(formatted)
	t.equal(parsed, { repo = repo, number = number })
end)

t.case("remote_to_repo normalizes HTTPS, SSH, and git@ GitHub URLs", function()
	t.equal(gh.remote_to_repo("https://github.com/acme/widgets.git"), "acme/widgets")
	t.equal(gh.remote_to_repo("https://github.com/acme/widgets/"), "acme/widgets")
	t.equal(gh.remote_to_repo("git@github.com:acme/widgets.git"), "acme/widgets")
	t.equal(gh.remote_to_repo("ssh://git@github.com/acme/widgets.git"), "acme/widgets")
	t.equal(gh.remote_to_repo("https://gitlab.com/acme/widgets.git"), nil)
	t.equal(gh.remote_to_repo("https://github.com/acme/.."), nil)
end)

t.case("parse_tasks and toggle_task preserve surrounding markdown", function()
	local body = "# Plan\n\n- [ ] Write transport\n- [x] Add tests\n* [ ] Ship\n"
	local tasks = gh.parse_tasks(body)
	t.equal(#tasks, 3)
	t.equal(tasks[1], { text = "Write transport", done = false, line = 3 })
	t.equal(tasks[2], { text = "Add tests", done = true, line = 4 })
	t.equal(tasks[3], { text = "Ship", done = false, line = 5 })

	local updated, ok = gh.toggle_task(body, 1, true)
	t.equal(ok, true)
	t.equal(gh.parse_tasks(updated)[1].done, true)
	t.equal(gh.parse_tasks(updated)[2].done, true)
	t.equal(gh.parse_tasks(updated)[3].done, false)

	local unchanged, missing = gh.toggle_task(body, 9, true)
	t.equal(missing, false)
	t.equal(unchanged, body)
end)

t.property("toggle_task flips only the targeted item and round-trips", function(draw)
	local count = draw(g.integers({ min = 1, max = 6 }))
	local lines = { "Intro line" }
	local initial = {}
	for i = 1, count do
		local done = draw(g.booleans())
		table.insert(initial, done)
		table.insert(lines, (if done then "- [x] " else "- [ ] ") .. "item " .. tostring(i))
	end
	local body = table.concat(lines, "\n")
	local idx = draw(g.integers({ min = 1, max = count }))
	local toggled, ok = gh.toggle_task(body, idx, not initial[idx])
	t.equal(ok, true)
	local after = gh.parse_tasks(toggled)
	t.equal(#after, count)
	for i = 1, count do
		if i == idx then
			t.equal(after[i].done, not initial[i])
		else
			t.equal(after[i].done, initial[i])
		end
	end
	local restored = gh.toggle_task(toggled, idx, initial[idx])
	t.equal(restored, body)
end)

t.case("rest handles normal replies and structured rate limits", function()
	local fake = gh.fake({ user = "octo" })
	local run = t.run({ github = fake.handler })

	local first = run:call(function()
		local res, err = gh.rest("GET", "/user")
		return { res = res, err = err }
	end)
	t.equal(first.err, nil)
	t.equal(first.res.status, 200)
	t.equal(first.res.data.login, "octo")

	fake.set_rate_limit(1800000000)
	local second = run:call(function()
		local res, err = gh.rest("GET", "/user")
		return { res = res, err = err }
	end)
	t.equal(second.res, nil)
	t.equal(second.err.kind, "rate_limited")
	t.equal(second.err.retry_at, 1800000000)
end)

t.case("pages follows Link rel=next headers and respects limit", function()
	local fake = gh.fake({
		routes = {
			["GET /repos/acme/api/issues?state=open&per_page=2&page=1"] = {
				status = 200,
				headers = {
					link = '<https://api.github.com/repos/acme/api/issues?state=open&per_page=2&page=2>; rel="next"',
				},
				json = { { number = 1 }, { number = 2 } },
			},
			["GET /repos/acme/api/issues?state=open&per_page=2&page=2"] = {
				status = 200,
				headers = {
					link = '<https://api.github.com/repos/acme/api/issues?state=open&per_page=2&page=1>; rel="prev"',
				},
				json = { { number = 3 }, { number = 4 } },
			},
		},
	})
	local run = t.run({ github = fake.handler })

	local first = run:call(function()
		local items, err, meta = gh.pages("/repos/acme/api/issues", {
			query = { state = "open" },
			per_page = 2,
		})
		return { items = items, err = err, meta = meta }
	end)
	t.equal(first.err, nil)
	t.equal(#first.items, 4)
	t.equal(first.meta.pages, 2)
	t.equal(first.meta.truncated, false)

	local second = run:call(function()
		local items, err, meta = gh.pages("/repos/acme/api/issues", {
			query = { state = "open" },
			per_page = 2,
			limit = 3,
		})
		return { items = items, err = err, meta = meta }
	end)
	t.equal(second.err, nil)
	t.equal(#second.items, 3)
	t.equal(second.meta.truncated, true)
end)

t.case("graphql and graphql_pages iterate Relay cursors and surface errors", function()
	local fake = gh.fake({
		graphql = function(body)
			if body.variables and body.variables.cursor == "c1" then
				return {
					status = 200,
					json = {
						data = {
							repository = {
								issues = {
									nodes = { { number = 3 } },
									pageInfo = { hasNextPage = false, endCursor = "c2" },
								},
							},
						},
					},
				}
			end
			if body.query == "bad" then
				return {
					status = 200,
					json = { errors = { { message = "Field not found" } } },
				}
			end
			return {
				status = 200,
				json = {
					data = {
						repository = {
							issues = {
								nodes = { { number = 1 }, { number = 2 } },
								pageInfo = { hasNextPage = true, endCursor = "c1" },
							},
						},
					},
				},
			}
		end,
	})
	local run = t.run({ github = fake.handler })

	local paged = run:call(function()
		local items, err, meta = gh.graphql_pages("query Issues($cursor: String) { ... }", {}, {
			path = { "repository", "issues" },
		})
		return { items = items, err = err, meta = meta }
	end)
	t.equal(paged.err, nil)
	t.equal(#paged.items, 3)
	t.equal(paged.meta.pages, 2)
	t.equal(paged.meta.truncated, false)

	local bad = run:call(function()
		local data, err = gh.graphql("bad", {})
		return { data = data, err = err }
	end)
	t.equal(bad.data, nil)
	t.equal(bad.err.kind, "graphql")
	t.equal(bad.err.message, "Field not found")
end)

t.case("download_log returns tailed lines from fake GitHub", function()
	local fake = gh.fake({
		logs = {
			[42] = "step 1\nstep 2\nstep 3\nFAIL test_x",
		},
	})
	local run = t.run({ github = fake.handler, github_log = fake.log_handler })

	local out = run:call(function()
		local res, err = gh.download_log("acme/api", 42, { tail_lines = 2 })
		return { res = res, err = err }
	end)
	t.equal(out.err, nil)
	t.equal(out.res.total_lines, 4)
	t.equal(out.res.truncated, true)
	t.equal(out.res.text, "step 3\nFAIL test_x")
end)

t.case("issues domain filters out PRs, strips URL bloat, and supports mutations", function()
	local fake = gh.fake({
		routes = {
			["GET /repos/acme/api/issues?labels=bug&state=open&per_page=10&page=1"] = {
				json = {
					{
						number = 10,
						title = "Crash on boot",
						body = "Stack trace",
						state = "open",
						user = { login = "alice", followers_url = "https://api.github.com/users/alice/followers" },
						labels = { { name = "bug", color = "f00" } },
						assignees = { { login = "bob" } },
						comments = 2,
						created_at = "2026-12-01T00:00:00Z",
						updated_at = "2026-12-02T00:00:00Z",
						html_url = "https://github.com/acme/api/issues/10",
						events_url = "https://api.github.com/repos/acme/api/issues/10/events",
					},
					{
						number = 11,
						title = "PR returned by /issues",
						pull_request = { url = "https://api.github.com/repos/acme/api/pulls/11" },
					},
				},
			},
			["GET /repos/acme/api/issues/11"] = {
				json = { number = 11, title = "PR", pull_request = {} },
			},
			["POST /repos/acme/api/issues"] = {
				status = 201,
				json = { number = 12, title = "New bug", body = "Details", state = "open", html_url = "https://github.com/acme/api/issues/12" },
			},
			["POST /repos/acme/api/issues/12/comments"] = {
				status = 201,
				json = { id = 501, user = { login = "bot" }, body = "Fixed in #13", html_url = "https://github.com/acme/api/issues/12#issuecomment-501" },
			},
			["PATCH /repos/acme/api/issues/12"] = {
				status = 200,
				json = { number = 12, title = "New bug", state = "closed", state_reason = "completed", html_url = "https://github.com/acme/api/issues/12" },
			},
		},
	})
	local run = t.run({ github = fake.handler })

	local listed = run:call(function()
		local items, err = gh.issues.list("acme/api", { labels = { "bug" }, limit = 10 })
		return { items = items, err = err }
	end)
	t.equal(listed.err, nil)
	t.equal(#listed.items, 1)
	t.equal(listed.items[1].number, 10)
	t.equal(listed.items[1].author, "alice")
	t.equal(listed.items[1].labels, { "bug" })
	t.equal(listed.items[1].assignees, { "bob" })
	t.equal(listed.items[1].events_url, nil)

	local pr_as_issue = run:call(function()
		local item, err = gh.issues.get("acme/api", 11)
		return { item = item, err = err }
	end)
	t.equal(pr_as_issue.item, nil)
	t.contains(pr_as_issue.err, "pull request")

	local closed = run:call(function()
		local created, err1 = gh.issues.create("acme/api", { title = "New bug", body = "Details" })
		if err1 then
			return { err = err1 }
		end
		local item, err2 = gh.issues.close("acme/api", created.number, { comment = "Fixed in #13", reason = "completed" })
		return { item = item, err = err2 }
	end)
	t.equal(closed.err, nil)
	t.equal(closed.item.state, "closed")
	t.equal(closed.item.state_reason, "completed")
end)

t.case("pulls domain projects PRs, files, and reviews cleanly", function()
	local fake = gh.fake({
		routes = {
			["GET /repos/acme/api/pulls?base=main&state=open&per_page=30&page=1"] = {
				json = {
					{
						number = 42,
						title = "Add github stdlib",
						body = "Summary",
						state = "open",
						draft = true,
						user = { login = "dev" },
						head = { ref = "feat/gh", sha = "abc123", repo = { full_name = "acme/api" } },
						base = { ref = "main", sha = "def456", repo = { full_name = "acme/api" } },
						requested_reviewers = { { login = "reviewer" } },
						html_url = "https://github.com/acme/api/pull/42",
					},
				},
			},
			["GET /repos/acme/api/pulls/42/files?per_page=30&page=1"] = {
				json = {
					{ filename = "src/lib.rs", status = "modified", additions = 12, deletions = 3, changes = 15, patch = "@@ -1 +1 @@" },
				},
			},
			["GET /repos/acme/api/pulls/42/reviews?per_page=30&page=1"] = {
				json = {
					{ id = 9, user = { login = "reviewer" }, state = "APPROVED", body = "LGTM", commit_id = "abc123", submitted_at = "2026-12-03T00:00:00Z" },
				},
			},
		},
	})
	local run = t.run({ github = fake.handler })

	local out = run:call(function()
		local prs, err1 = gh.pulls.list("acme/api", { base = "main" })
		local files, err2 = gh.pulls.files("acme/api", 42)
		local reviews, err3 = gh.pulls.reviews("acme/api", 42)
		return { prs = prs, files = files, reviews = reviews, err = err1 or err2 or err3 }
	end)
	t.equal(out.err, nil)
	t.equal(out.prs[1].state, "draft")
	t.equal(out.prs[1].head, { ref = "feat/gh", sha = "abc123", repo = "acme/api" })
	t.equal(out.prs[1].requested_reviewers, { "reviewer" })
	t.equal(out.files[1].path, "src/lib.rs")
	t.equal(out.files[1].additions, 12)
	t.equal(out.reviews[1].state, "APPROVED")
end)

t.case("actions domain lists runs, fetches failed-only run_logs, and dispatches/reruns", function()
	local fake = gh.fake({
		routes = {
			["GET /repos/acme/api/actions/workflows/ci.yml/runs?branch=main&per_page=5&page=1"] = {
				json = {
					workflow_runs = {
						{
							id = 900,
							name = "CI",
							workflow_id = 1,
							run_number = 77,
							head_branch = "main",
							head_sha = "sha900",
							event = "push",
							status = "completed",
							conclusion = "failure",
							actor = { login = "alice" },
							html_url = "https://github.com/acme/api/actions/runs/900",
						},
					},
				},
			},
			["GET /repos/acme/api/actions/runs/900/jobs?per_page=30&page=1"] = {
				json = {
					jobs = {
						{ id = 901, run_id = 900, name = "lint", status = "completed", conclusion = "success", steps = {} },
						{
							id = 902,
							run_id = 900,
							name = "test",
							status = "completed",
							conclusion = "failure",
							steps = { { name = "nextest", number = 3, status = "completed", conclusion = "failure" } },
						},
					},
				},
			},
			["POST /repos/acme/api/actions/workflows/deploy.yml/dispatches"] = { status = 204 },
			["POST /repos/acme/api/actions/runs/900/rerun-failed-jobs"] = { status = 201 },
		},
		logs = {
			[901] = "lint ok",
			[902] = "running 10 tests\ntest a ... ok\ntest b ... FAILED\nassertion failed",
		},
	})
	local run = t.run({ github = fake.handler, github_log = fake.log_handler })

	local out = run:call(function()
		local runs, err1 = gh.actions.runs("acme/api", { workflow = "ci.yml", branch = "main", limit = 5 })
		local logs, err2 = gh.actions.run_logs("acme/api", 900, { failed_only = true, tail_lines = 2 })
		local disp, err3 = gh.actions.dispatch("acme/api", "deploy.yml", { ref = "main", inputs = { env = "staging" } })
		local rerun, err4 = gh.actions.rerun("acme/api", 900, { failed_only = true })
		return { runs = runs, logs = logs, disp = disp, rerun = rerun, err = err1 or err2 or err3 or err4 }
	end)
	t.equal(out.err, nil)
	t.equal(#out.runs, 1)
	t.equal(out.runs[1].conclusion, "failure")
	t.equal(#out.logs, 1)
	t.equal(out.logs[1].job_id, 902)
	t.equal(out.logs[1].text, "test b ... FAILED\nassertion failed")
	t.equal(out.disp.dispatched, true)
	t.equal(out.rerun.failed_only, true)
end)

t.case("repos and search domains project releases, compare, and issue search", function()
	local fake = gh.fake({
		routes = {
			["GET /repos/acme/api/releases?per_page=10&page=1"] = {
				json = {
					{ id = 1, tag_name = "v1.2.0", name = "1.2.0", body = "Notes", draft = false, prerelease = false, author = { login = "rel" }, html_url = "https://github.com/acme/api/releases/tag/v1.2.0" },
				},
			},
			["GET /repos/acme/api/compare/v1.2.0...main"] = {
				json = {
					status = "ahead",
					ahead_by = 2,
					behind_by = 0,
					total_commits = 2,
					commits = { { sha = "c1", commit = { message = "feat: x", author = { name = "Alice", date = "2026-12-01Z" } }, author = { login = "alice" } } },
					files = { { filename = "README.md", status = "modified", additions = 3, deletions = 1, changes = 4 } },
					html_url = "https://github.com/acme/api/compare/v1.2.0...main",
				},
			},
			["GET /search/issues?per_page=5&q=repo%3Aacme%2Fapi%20is%3Aopen"] = {
				json = {
					total_count = 1,
					incomplete_results = false,
					items = {
						{
							number = 5,
							repository_url = "https://api.github.com/repos/acme/api",
							title = "Open task",
							state = "open",
							user = { login = "alice" },
							labels = { { name = "P1" } },
							html_url = "https://github.com/acme/api/issues/5",
						},
					},
				},
			},
		},
	})
	local run = t.run({ github = fake.handler })

	local out = run:call(function()
		local rels, err1 = gh.repos.releases("acme/api", { limit = 10 })
		local cmp, err2 = gh.repos.compare("acme/api", "v1.2.0", "main")
		local found, err3 = gh.search.issues("repo:acme/api is:open", { limit = 5 })
		return { rels = rels, cmp = cmp, found = found, err = err1 or err2 or err3 }
	end)
	t.equal(out.err, nil)
	t.equal(out.rels[1].tag, "v1.2.0")
	t.equal(out.cmp.ahead_by, 2)
	t.equal(out.cmp.commits[1].author, "alice")
	t.equal(out.found.total_count, 1)
	t.equal(out.found.items[1].repo, "acme/api")
	t.equal(out.found.items[1].is_pull, false)
end)
