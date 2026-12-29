-- The forge: who is signed in, the repositories the app reaches, page by
-- page, one of each and the most recently pushed first; whether it can
-- push to one; a pull request with its reviewers; and how its checks
-- stand.
local heiko = require("heiko")
local t = heiko.test
local github = require("github")
local h = require("test_support")
local repo = h.repo

t.case("the account is who signed in, none signed out", function()
	local r = h.authed({})
	-- None comes back as nil: the harness gives a hook's JSON null so.
	t.equal(r:forge("account", {}), nil)
	r.app_store.account = { user = "octo" }
	t.equal(r:forge("account", {}), "octo")
end)

t.case("repositories come from the app's installations, one of each, the newest first", function()
	local r = h.authed({
		["GET /user/installations?per_page=100&page=1"] = { json = { installations = { { id = 1 }, { id = 2 } } } },
		["GET /user/installations/1/repositories?per_page=100&page=1"] = {
			json = { repositories = { repo("a/old", "2026-01-01"), repo("a/new", "2026-11-01") } },
		},
		["GET /user/installations/2/repositories?per_page=100&page=1"] = {
			json = { repositories = { repo("a/new", "2026-11-01"), repo("b/mid", "2026-06-01") } },
		},
	})
	local names = {}
	for _, found in ipairs(r:forge("repos", {})) do
		table.insert(names, found.name)
	end
	t.equal(names, { "a/new", "b/mid", "a/old" })
end)

t.case("every page of repositories is read, and the person's own without installations", function()
	local first = {}
	for n = 1, github.PER_PAGE do
		table.insert(first, repo("o/r" .. n, string.format("2026-01-%02d", 1 + n % 28)))
	end
	local r, asked = h.authed({
		["GET /user/installations?per_page=100&page=1"] = { status = 403, json = {} },
		["GET /user/repos?sort=pushed&per_page=100&page=1"] = { json = first },
		["GET /user/repos?sort=pushed&per_page=100&page=2"] = { json = { repo("o/last", "2026-12-01") } },
	})
	local found = r:forge("repos", {})
	t.equal(#found, github.PER_PAGE + 1)
	t.equal(found[1].name, "o/last")
	t.equal(asked[#asked].path, "/user/repos?sort=pushed&per_page=100&page=2")
end)

t.case("a failed page is an error", function()
	local r = h.authed({
		["GET /user/installations?per_page=100&page=1"] = { json = { installations = { { id = 7 } } } },
		["GET /user/installations/7/repositories?per_page=100&page=1"] = { status = 502, json = {} },
	})
	t.errors(function()
		r:forge("repos", {})
	end, "GitHub answered 502 for the repositories of installation 7")
end)

t.case("can push needs the person's right and the app's, which writes only where it is installed", function()
	local r = h.authed({
		["GET /repos/o/yes"] = { json = { permissions = { push = true } } },
		["GET /repos/o/read"] = { json = { permissions = { push = false } } },
		-- The person may push, but the app is not installed on it.
		["GET /repos/o/elsewhere"] = { json = { permissions = { push = true } } },
		-- The person may push, and the app is installed, but reads only.
		["GET /repos/o/reads"] = { json = { permissions = { push = true } } },
		["GET /repos/o/gone"] = { status = 404, json = {} },
		["GET /repos/o/bad"] = { status = 401, json = {} },
		["GET /user/installations?per_page=100&page=1"] = {
			json = {
				installations = {
					{ id = 7, permissions = { contents = "write" } },
					{ id = 8, permissions = { contents = "read" } },
				},
			},
		},
		["GET /user/installations/7/repositories?per_page=100&page=1"] = {
			json = { repositories = { repo("o/yes", "2026-01-01") } },
		},
		["GET /user/installations/8/repositories?per_page=100&page=1"] = {
			json = { repositories = { repo("o/reads", "2026-01-01") } },
		},
	})
	t.equal(r:forge("can_push", { repo = "o/yes" }), true)
	t.equal(r:forge("can_push", { repo = "o/read" }), false)
	t.equal(r:forge("can_push", { repo = "o/elsewhere" }), false)
	t.equal(r:forge("can_push", { repo = "o/reads" }), false)
	t.equal(r:forge("can_push", { repo = "o/gone" }), false)
	t.errors(function()
		r:forge("can_push", { repo = "o/bad" })
	end, "GitHub did not accept the token.")
end)

t.case("can push trusts repository permissions for personal access tokens", function()
	local r = h.authed({
		["GET /repos/o/yes"] = { json = { permissions = { push = true } } },
		["GET /repos/o/read"] = { json = { permissions = { push = false } } },
		["GET /user/installations?per_page=100&page=1"] = { status = 403, json = {} },
	})
	t.equal(r:forge("can_push", { repo = "o/yes" }), true)
	t.equal(r:forge("can_push", { repo = "o/read" }), false)
end)

t.case("publication needs a PR number, a URL and a confirmed merge", function()
	local function open(value, reason)
		local r, asked = h.authed({ ["POST /repos/o/r/pulls"] = { status = 201, json = value } })
		t.errors(function()
			r:forge("open_pull", {
				repo = "o/r", title = "T", body = "B", head = "h", base = "main", expected_head = "abc", reviewers = { "ann" },
			})
		end, reason)
		t.equal(#asked, 1)
	end
	open({ number = 0, html_url = "https://github.com/o/r/pull/0" }, "Expected a positive GitHub item number")
	open({ number = 2 }, "Missing pull request URL")
	local r, asked = h.authed({
		["PUT /repos/o/r/pulls/10/merge"] = { json = { merged = false, message = "Head changed" } },
		["GET /repos/o/r/pulls/10"] = { json = { number = 10, merged = false, draft = false, head = { sha = "a" } } },
		["GET /repos/o/r/pulls/11"] = { json = { number = 11, state = "open", merged = false, draft = false } },
	})
	t.errors(function()
		r:forge("merge_pull", { repo = "o/r", number = 10, sha = "" })
	end, "Missing expected pull request head")
	t.equal(#asked, 0)
	t.errors(function()
		r:forge("merge_pull", { repo = "o/r", number = 10, sha = "a" })
	end, "Head changed")
	t.errors(function()
		r:forge("pull_status", { repo = "o/r", number = 10 })
	end, "Invalid pull request status")
	t.errors(function()
		r:forge("pull_status", { repo = "o/r", number = 11 })
	end, "Missing pull request head")
	t.equal(#asked, 3)
end)

local function pull_response(number)
	return {
		number = number,
		html_url = "https://github.com/o/r/pull/" .. tostring(number),
		head = { ref = "h", sha = "abc", repo = { full_name = "o/r" } },
		base = { ref = "main", repo = { full_name = "o/r" } },
	}
end

t.case("a lost response resolves only to the same pushed target, even after closing", function()
	local query = "GET /repos/o/r/pulls?state=all&head=o%3Aheiko%2Fh&per_page=2"
	local pull = { repo = "o/r", head = "heiko/h", expected_head = "abc", base = "main" }
	local pr = pull_response(42)
	pr.head.ref = pull.head
	pr.state = "closed"
	local function lookup(rows)
		local r = h.authed({ [query] = { json = rows } })
		return r:forge("find_pull", pull)
	end
	t.errors(function() lookup({ pr }) end, "The existing pull request lacks this publication's marker")
	pr.body = "Reviewed description\n\n<!-- heiko:publication heiko/h@abc -->"
	t.equal(lookup({ pr }), { number = 42, url = pr.html_url })
	t.errors(function() lookup({ pr, pr }) end, "Cannot identify a unique pull request for the pushed branch")
	pr.base.ref = "release"
	t.errors(function() lookup({ pr }) end, "GitHub returned a different pull request target")
	pr.base.ref = pull.base
	pr.head.repo.full_name = "fork/r"
	t.errors(function() lookup({ pr }) end, "GitHub returned a different pull request target")
	pr.head.repo.full_name = "o/r"
	pr.head.sha = "different"
	t.errors(function() lookup({ pr }) end, "The pull request branch moved after the push")
	local function missing(sha)
		local r = h.authed({
			[query] = { json = json.decode("[]") },
			["GET /repos/o/r/git/ref/heads/heiko/h"] = { json = { ref = "refs/heads/heiko/h", object = { sha = sha } } },
		})
		return r:forge("find_pull", pull)
	end
	t.equal(missing("abc"), nil)
	t.errors(function() missing("def") end, "The branch moved after the push")
end)

t.case("a pull request opens and asks its reviewers", function()
	local r, asked = h.authed({
		["POST /repos/o/r/pulls"] = { status = 201, json = pull_response(42) },
		["POST /repos/o/r/pulls/42/requested_reviewers"] = { status = 201, json = {} },
	})
	t.equal(
		r:forge("open_pull", { repo = "o/r", title = "T", body = "B", head = "h", expected_head = "abc", base = "main", draft = false, reviewers = { "ann" } }),
		{ number = 42, url = "https://github.com/o/r/pull/42" }
	)
	t.equal(json.decode(asked[1].body), { title = "T", body = "B\n\n<!-- heiko:publication h@abc -->", head = "h", base = "main", draft = false })
	t.equal(json.decode(asked[2].body), { reviewers = { "ann" } })
	local refused = h.authed({ ["POST /repos/o/r/pulls"] = { status = 403, json = { message = "Resource not accessible" } } })
	t.errors(function()
		refused:forge("open_pull", { repo = "o/r", title = "T", body = "", head = "h", expected_head = "abc", base = "main" })
	end, "GitHub refused to open the pull request (403: Resource not accessible). heiko's app needs contents and pull requests write access to the repository.")
end)

t.case("open_pull keeps an opened pull request when requesting reviewers fails", function()
	local r, asked = h.authed({
		["POST /repos/o/r/pulls"] = { status = 201, json = pull_response(77) },
		["POST /repos/o/r/pulls/77/requested_reviewers"] = { status = 422, json = { message = "Reviews may only be requested from collaborators." } },
	})
	t.equal(
		r:forge("open_pull", { repo = "o/r", title = "T", body = "B", head = "h", expected_head = "abc", base = "main", draft = false, reviewers = { "outsider" } }),
		{ number = 77, url = "https://github.com/o/r/pull/77" }
	)
	t.equal(#asked, 2)
end)

-- GitHub's check run states, and the conclusions a completed run has
-- (a run not completed has none).
local STATUSES = { "queued", "in_progress", "waiting", "requested", "pending", "completed" }
local CONCLUSIONS = { "success", "failure", "neutral", "cancelled", "skipped", "timed_out", "action_required", "stale" }
local FAILING = { failure = true, cancelled = true, timed_out = true, action_required = true, stale = true }

local function checks(runs)
	return h.authed({ ["GET /repos/o/r/commits/abc/check-runs?per_page=100&page=1"] = { json = { check_runs = runs } } })
		:forge("checks", { repo = "o/r", head = "abc" })
end

-- What the runs come to: any failing run fails them, else any run not
-- completed keeps them running, else none at all is none, else they
-- passed.
local function stand(runs)
	local running = false
	for _, run in ipairs(runs) do
		if FAILING[run.conclusion] then
			return "failed"
		end
		running = running or run.status ~= "completed"
	end
	if running then
		return "running"
	elseif #runs == 0 then
		return "none"
	end
	return "passed"
end

local check_run = t.gen.composite(function(draw)
	local status = draw(t.gen.sampled_from(STATUSES))
	if status == "completed" then
		return { status = status, conclusion = draw(t.gen.sampled_from(CONCLUSIONS)) }
	end
	return { status = status }
end)

t.property("checks stand as their runs do, in any order", function(draw)
	local runs = draw(t.gen.lists(check_run, { max = 6 }))
	local want = stand(runs)
	t.equal(checks(runs), want)
	local shuffled = {}
	for at, run in ipairs(runs) do
		shuffled[at] = run
	end
	for i = #shuffled, 2, -1 do
		local j = draw(t.gen.integers({ min = 1, max = i }))
		shuffled[i], shuffled[j] = shuffled[j], shuffled[i]
	end
	t.equal(checks(shuffled), want)
end)

t.case("a failed run fails the checks while another still runs", function()
	t.equal(checks({ { status = "completed", conclusion = "timed_out" }, { status = "in_progress" } }), "failed")
end)

t.case("neutral and skipped runs pass", function()
	t.equal(
		checks({
			{ status = "completed", conclusion = "neutral" },
			{ status = "completed", conclusion = "skipped" },
		}),
		"passed"
	)
end)

t.case("a stale run fails the checks", function()
	t.equal(
		checks({
			{ status = "completed", conclusion = "success" },
			{ status = "completed", conclusion = "stale" },
		}),
		"failed"
	)
end)

t.case("checks paginate across more than 100 check runs", function()
	local page1 = {}
	for _ = 1, github.PER_PAGE do
		table.insert(page1, { status = "completed", conclusion = "success" })
	end
	local r = h.authed({
		["GET /repos/o/r/commits/abc/check-runs?per_page=100&page=1"] = { json = { check_runs = page1 } },
		["GET /repos/o/r/commits/abc/check-runs?per_page=100&page=2"] = {
			json = { check_runs = { { status = "completed", conclusion = "failure" } } },
		},
	})
	t.equal(r:forge("checks", { repo = "o/r", head = "abc" }), "failed")
end)

t.property("a form value encodes to unreserved characters and escapes, and back", function(draw)
	local g = t.gen
	local value = draw(g.one_of({ g.text({ max = 40 }), g.from_regex("[A-Za-z0-9_.~:/ %+&=-]{0,40}") }))
	local encoded = github.encode(value)
	t.equal(string.find(encoded, "[^A-Za-z0-9%-_%.~%%]") == nil, true, encoded)
	local decoded = string.gsub(encoded, "%%(%x%x)", function(hex)
		return string.char(tonumber(hex, 16))
	end)
	t.equal(decoded, value)
	for hex in string.gmatch(encoded, "%%(%x%x)") do
		t.equal(hex, string.upper(hex))
		local char = string.char(tonumber(hex, 16))
		t.equal(string.find(char, "[A-Za-z0-9%-_%.~]") == nil, true, "needless escape of " .. char)
	end
end)

t.case("a refused push says the app writes only where it is installed, and where to add it", function()
	local r = h.authed({})
	local why = r:forge("refused", { repo = "cfcosta/rust-dev-tools.nix" })
	t.contains(why, "GitHub refused the push to cfcosta/rust-dev-tools.nix")
	t.contains(why, "/installations/new")
end)

t.case("pull_status reports open/draft/merged/closed, reviews, and check standing", function()
	local r = h.authed({
		["GET /repos/o/r/pulls/10"] = {
			json = {
				number = 10,
				state = "open",
				draft = false,
				merged = false,
				mergeable = true,
				head = { sha = "sha10" },
				requested_reviewers = {},
			},
		},
		["GET /repos/o/r/pulls/10/reviews?per_page=100&page=1"] = {
			json = {
				{ user = { login = "ann" }, state = "CHANGES_REQUESTED" },
				{ user = { login = "ann" }, state = "APPROVED" },
			},
		},
		["GET /repos/o/r/commits/sha10/check-runs?per_page=100&page=1"] = {
			json = { check_runs = { { status = "completed", conclusion = "success" } } },
		},
		["GET /repos/o/r/pulls/11"] = {
			json = {
				number = 11,
				state = "closed",
				draft = false,
				merged = true,
				head = { sha = "sha11" },
			},
		},
	})
	t.equal(r:forge("pull_status", { repo = "o/r", number = 10 }), {
		state = "open",
		head_sha = "sha10",
		mergeable = true,
		review = "approved",
		checks = "passed",
	})
	t.equal(r:forge("pull_status", { repo = "o/r", number = 11 }), {
		state = "merged",
		head_sha = "sha11",
		mergeable = json.null,
		review = "none",
		checks = "none",
	})
end)

local function preflight()
	local pr = pull_response(42)
	pr.state, pr.draft, pr.merged, pr.mergeable = "open", false, false, true
	pr.user = { login = "owner" }
	pr.requested_reviewers, pr.requested_teams = json.decode("[]"), json.decode("[]")
	local f = {
		pr = pr,
		reviews = { { user = { login = "ann" }, state = "APPROVED", commit_id = "abc" } },
		permission = { json = { user = { login = "ann" }, permission = "write" } },
		runs = { total_count = 0, check_runs = json.decode("[]") },
		combined = { sha = "abc", state = "pending", total_count = 0, statuses = json.decode("[]") },
	}
	local r, asked = h.authed({
		["GET /repos/o/r/pulls/42"] = { json = pr },
		["GET /repos/o/r/pulls/42/reviews?per_page=100&page=1"] = { json = f.reviews },
		["GET /repos/o/r/collaborators/ann/permission"] = f.permission,
		["GET /repos/o/r/commits/abc/check-runs?per_page=100&page=1"] = { json = f.runs },
		["GET /repos/o/r/commits/abc/status"] = { json = f.combined },
	})
	return function()
		return r:forge("pull_status", {
			repo = "o/r", number = 42, expected = { base = "main", branch = "h", sha = "abc" },
		})
	end, f, asked
end

t.case("agent merge binds both repositories, refs and commit even on recovery", function()
	local read, f, asked = preflight()
	f.pr.merged, f.pr.state = true, "closed"
	t.equal(read().state, "merged")
	t.equal(#asked, 1)
	for _, side in ipairs({ f.pr.head, f.pr.base }) do
		side.repo.full_name = "fork/r"
		t.errors(read, "GitHub returned a different pull request target")
		side.repo.full_name = "o/r"
		local ref = side.ref
		side.ref = "other"
		t.errors(read, "GitHub returned a different pull request target")
		side.ref = ref
	end
	f.pr.head.sha = "new"
	t.errors(read, "The pull request branch moved after the push")
end)

t.case("agent merge requires independent write access and approval of this commit", function()
	local read, f, asked = preflight()
	table.insert(f.reviews, { user = { login = "Ann" }, state = "APPROVED", commit_id = "abc" })
	t.equal(read(), { state = "open", head_sha = "abc", mergeable = true, review = "approved", checks = "none" })
	t.equal(#asked, 5)
	f.reviews[2].commit_id = "obsolete"
	t.equal(read().review, "none")
	f.reviews[2].commit_id = nil
	t.equal(read().review, "none")
	f.reviews[2].commit_id = "abc"
	f.pr.user.login = "ANN"
	t.equal(read().review, "none")
	f.pr.user.login = "owner"
	f.permission.json.permission = "read"
	t.equal(read().review, "none")
	f.permission.json.permission = "admin"
	f.permission.status = 403
	t.equal(read().review, "none")
end)

t.case("agent merge waits for reviewers, teams and outstanding change requests", function()
	local read, f = preflight()
	f.pr.requested_reviewers = { { login = "ben" } }
	t.equal(read().review, "pending")
	f.pr.requested_reviewers = json.decode("[]")
	f.pr.requested_teams = { { slug = "team" } }
	t.equal(read().review, "pending")
	f.pr.requested_teams = json.decode("[]")
	table.insert(f.reviews, { user = { login = "ben" }, state = "CHANGES_REQUESTED" })
	t.equal(read().review, "changes_requested")
end)

t.case("agent merge checks combined commit statuses as well as complete check runs", function()
	local read, f = preflight()
	local run = { status = "completed", conclusion = "success", head_sha = "abc" }
	f.runs.total_count, f.runs.check_runs = 1, { run }
	t.equal(read().checks, "passed")
	f.combined.total_count, f.combined.statuses = 1, { { state = "pending" } }
	t.equal(read().checks, "running")
	for _, state in ipairs({ "error", "failure", "success" }) do
		f.combined.state, f.combined.statuses[1].state = state, state
		t.equal(read().checks, if state == "success" then "passed" else "failed")
	end
	f.combined.sha = "other"
	t.equal(read().checks, "failed")
	f.combined.sha = "abc"
	run.conclusion = nil
	t.equal(read().checks, "failed")
	f.runs.total_count = 2
	t.errors(read, "Incomplete GitHub check runs")
	f.runs.check_runs = nil
	t.errors(read, "Invalid GitHub response list")
end)

t.case("the issue and pull paths cannot return each other's items or another number", function()
	local r, asked = h.authed({
		["GET /repos/o/r/issues/3"] = {
			json = { number = 3, title = "A PR", state = "open", pull_request = { url = "pr" } },
		},
		["GET /repos/o/r/pulls/3"] = {
			json = { number = 4, state = "open", merged = false, draft = false, head = { sha = "other" } },
		},
	})
	t.errors(function()
		r:forge("fetch_issue", { repo = "o/r", number = 3 })
	end, "This number identifies a pull request")
	t.errors(function()
		r:forge("pull_status", { repo = "o/r", number = 3 })
	end, "Invalid pull request status")
	t.equal(#asked, 2)
end)

t.case("merge_pull and fetch_issue talk to GitHub's REST endpoints", function()
	local r, asked = h.authed({
		["PUT /repos/o/r/pulls/10/merge"] = { json = { sha = "merged-sha", merged = true } },
		["GET /repos/o/r/issues/7"] = {
			json = {
				number = 7,
				title = "Review an issue",
				body = "Track PRs per issue.",
				state = "open",
				html_url = "https://github.com/o/r/issues/7",
			},
		},
	})
	t.equal(
		r:forge("merge_pull", { repo = "o/r", number = 10, sha = "sha10", method = "squash" }),
		{ sha = "merged-sha" }
	)
	t.equal(json.decode(asked[1].body), { sha = "sha10", merge_method = "squash" })
	t.equal(r:forge("fetch_issue", { repo = "o/r", number = 7 }), {
		number = 7,
		title = "Review an issue",
		body = "Track PRs per issue.",
		state = "open",
		url = "https://github.com/o/r/issues/7",
	})
end)

local REVIEWERS = { "ann", "bob", "cam" }
local REVIEW_STATES = { "COMMENTED", "APPROVED", "CHANGES_REQUESTED", "DISMISSED" }

local review_gen = t.gen.composite(function(draw)
	return {
		user = { login = draw(t.gen.sampled_from(REVIEWERS)) },
		state = draw(t.gen.sampled_from(REVIEW_STATES)),
	}
end)

local function expected_review(reviews, waiting)
	local latest = {}
	for _, r in ipairs(reviews) do
		if r.state == "APPROVED" or r.state == "CHANGES_REQUESTED" or r.state == "DISMISSED" then
			latest[r.user.login] = r.state
		end
	end
	local approved = false
	for _, st in pairs(latest) do
		if st == "CHANGES_REQUESTED" then
			return "changes_requested"
		elseif st == "APPROVED" then
			approved = true
		end
	end
	if waiting then
		return "pending"
	elseif approved then
		return "approved"
	end
	return "none"
end

t.property("pull_status review standing follows latest non-comment verdict per reviewer", function(draw)
	local reviews = draw(t.gen.lists(review_gen, { max = 10 }))
	local waiting = draw(t.gen.booleans())
	local draft = draw(t.gen.booleans())
	local pr_state = draw(t.gen.sampled_from({ "open", "closed", "merged" }))
	local requested = waiting and { { login = "dan" } } or {}
	local r = h.authed({
		["GET /repos/o/r/pulls/42"] = {
			json = {
				number = 42,
				state = pr_state == "open" and "open" or "closed",
				draft = draft,
				merged = pr_state == "merged",
				mergeable = true,
				head = { sha = "sha42" },
				requested_reviewers = requested,
			},
		},
		["GET /repos/o/r/pulls/42/reviews?per_page=100&page=1"] = { json = reviews },
		["GET /repos/o/r/commits/sha42/check-runs?per_page=100&page=1"] = { json = { check_runs = {} } },
	})
	local status = r:forge("pull_status", { repo = "o/r", number = 42 })
	if pr_state == "merged" then
		t.equal(status.state, "merged")
		t.equal(status.review, "none")
		t.equal(status.checks, "none")
	elseif pr_state == "closed" then
		t.equal(status.state, "closed")
		t.equal(status.review, "none")
		t.equal(status.checks, "none")
	else
		t.equal(status.state, draft and "draft" or "open")
		t.equal(status.review, expected_review(reviews, waiting))
	end
end, { cases = 60 })
