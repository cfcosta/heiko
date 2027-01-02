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
