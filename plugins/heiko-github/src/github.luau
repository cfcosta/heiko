-- GitHub's web and API: the device sign-in, the account, the
-- repositories the app reaches, whether it can push to one, pull
-- requests, and their checks, each a request awaited in the hook that
-- asks; the token is the `github` secret, which the plugin never sees.
local heiko = require("heiko")
local endpoints = require("endpoints")

local github = {}

-- The secret the sign-in's token is kept in.
github.SECRET = "github"

-- Items per page of a GitHub list: its maximum.
github.PER_PAGE = 100

-- Safety cap on pagination loops.
github.MAX_PAGES = 50

-- Where to give the app access to more repositories.
function github.install_url()
	return "https://github.com/apps/" .. endpoints.app_slug .. "/installations/new"
end

-- `application/x-www-form-urlencoded` for one value.
function github.encode(value)
	return (
		string.gsub(value, "[^A-Za-z0-9%-_%.~]", function(char)
			return string.format("%%%02X", string.byte(char))
		end)
	)
end

local function form(fields)
	local parts = {}
	for _, field in ipairs(fields) do
		table.insert(parts, field[1] .. "=" .. github.encode(field[2]))
	end
	return table.concat(parts, "&")
end

-- A GitHub OAuth error, in words.
function github.explain(error, value)
	if error == "device_flow_disabled" then
		return "heiko's GitHub App does not allow signing in with a code yet: turn on Device Flow in the app's settings, or use a personal access token."
	elseif error == "expired_token" then
		return "The code expired. Ask for a new one."
	elseif error == "access_denied" then
		return "The sign-in was cancelled on GitHub."
	end
	if type(value.error_description) == "string" then
		return value.error_description
	end
	return "GitHub said " .. error
end

-- A form posted to GitHub's web, as its OAuth takes one: the JSON it
-- answers. `keep` saves a field of it as a secret, past the plugin.
local function post_form(path, fields, keep)
	local answer, err = heiko.http.request({
		method = "POST",
		url = endpoints.web .. path,
		headers = {
			accept = "application/json",
			["content-type"] = "application/x-www-form-urlencoded",
		},
		body = form(fields),
		keep = keep,
	})
	if answer == nil then
		error("Cannot reach GitHub: " .. tostring(err), 0)
	end
	if type(answer.json) ~= "table" then
		error("GitHub answered oddly: " .. tostring(answer.body), 0)
	end
	return answer.json, answer.kept
end

-- A request to GitHub's API with the sign-in's token: its status and the
-- JSON it answers (nil when it is none).
local function api(method, path, body)
	local headers = {
		accept = "application/vnd.github+json",
		authorization = "Bearer " .. heiko.secret(github.SECRET),
		["x-github-api-version"] = "2022-11-28",
	}
	if body ~= nil then
		headers["content-type"] = "application/json"
	end
	local answer, err = heiko.http.request({
		method = method,
		url = endpoints.api .. path,
		headers = headers,
		body = body and json.encode(body) or nil,
	})
	if answer == nil then
		error("Cannot reach GitHub: " .. tostring(err), 0)
	end
	return answer.status, answer.json
end

-- Starts a device sign-in: `{ device_code, user_code, verification_uri,
-- expires_in, interval }`.
function github.start_device()
	local value = post_form("/login/device/code", { { "client_id", endpoints.client_id } })
	if type(value.error) == "string" then
		error(github.explain(value.error, value), 0)
	end
	for _, name in ipairs({ "device_code", "user_code", "verification_uri" }) do
		if type(value[name]) ~= "string" then
			error("GitHub sent no `" .. name .. "`", 0)
		end
	end
	return {
		device_code = value.device_code,
		user_code = value.user_code,
		verification_uri = value.verification_uri,
		expires_in = type(value.expires_in) == "number" and value.expires_in or 900,
		interval = type(value.interval) == "number" and value.interval or 5,
	}
end

-- Where to enter a device code, without its scheme.
function github.address(uri)
	return (string.gsub(string.gsub(uri, "^https://", ""), "^http://", ""))
end

-- Polls a device sign-in: `{ pending = true }`, `{ slow_down = true }`,
-- `{ done = true, expires_in }` with the token kept as the secret, or
-- `{ failed = why }`.
function github.poll(device_code)
	local value, kept = post_form("/login/oauth/access_token", {
		{ "client_id", endpoints.client_id },
		{ "device_code", device_code },
		{ "grant_type", "urn:ietf:params:oauth:grant-type:device_code" },
	}, { secret = github.SECRET, from = "access_token" })
	if value.error == "authorization_pending" then
		return { pending = true }
	elseif value.error == "slow_down" then
		return { slow_down = true }
	elseif type(value.error) == "string" then
		return { failed = github.explain(value.error, value) }
	elseif kept then
		return { done = true, expires_in = type(value.expires_in) == "number" and value.expires_in or nil }
	end
	return { failed = "GitHub sent no token" }
end

-- The login the sign-in's token belongs to.
function github.user()
	local status, value = api("GET", "/user")
	if status == 401 then
		error("GitHub did not accept the token.", 0)
	end
	if type(value) == "table" and type(value.login) == "string" then
		return value.login
	end
	error("GitHub answered " .. tostring(status) .. " for the account", 0)
end

-- Every item of a paged list: `path` page by page, until a page comes
-- back short. `key` names the array in each page, or nil when the page
-- is it. Nil and the status of a page that failed.
local function all_pages(path, key, strict)
	local join = string.find(path, "?", 1, true) and "&" or "?"
	local items = {}
	local page = 1
	while page <= github.MAX_PAGES do
		local status, value = api("GET", path .. join .. "per_page=" .. github.PER_PAGE .. "&page=" .. page)
		if status ~= 200 then
			return nil, status
		end
		local list = if key and type(value) == "table" then value[key] else value
		if strict and not heiko.values.is_array(list) then
			error("Invalid GitHub response list", 0)
		end
		if type(list) ~= "table" then
			list = {}
		end
		for _, item in ipairs(list) do
			table.insert(items, item)
		end
		if #list < github.PER_PAGE then
			if strict and key and value.total_count ~= #items then
				error("Incomplete GitHub check runs", 0)
			end
			return items
		end
		page += 1
	end
	if strict then
		error("Too many pages to verify this pull request", 0)
	end
	return items
end

local function str_field(tbl, key, fallback)
	if type(tbl) == "table" and type(tbl[key]) == "string" then
		return tbl[key]
	end
	return fallback
end

local function item_number(number)
	if type(number) ~= "number" or number <= 0 or number > 9007199254740991 or number % 1 ~= 0 then
		error("Expected a positive GitHub item number", 0)
	end
	return number
end

local function required(text, field)
	if type(text) ~= "string" or not string.find(text, "%S") then
		error("Missing " .. field, 0)
	end
	return text
end

local function pull_path(repo, number, suffix)
	return "/repos/" .. repo .. "/pulls/" .. string.format("%d", item_number(number)) .. (suffix or "")
end

-- A repository as GitHub lists it, as the forge gives one.
local function forge_repo(repo)
	if type(repo.full_name) ~= "string" then
		return nil
	end
	return {
		name = repo.full_name,
		description = str_field(repo, "description", ""),
		branch = str_field(repo, "default_branch", "main"),
		pushed_at = str_field(repo, "pushed_at", ""),
	}
end

local function append_repos(found, repositories)
	for _, repo in ipairs(repositories) do
		local made = forge_repo(repo)
		if made then
			table.insert(found, made)
		end
	end
end

-- The repositories the sign-in reaches: through the app's installations,
-- else the person's own, each once, the most recently pushed first.
function github.repos()
	local found = {}
	local installations = all_pages("/user/installations", "installations")
	if installations then
		for _, installation in ipairs(installations) do
			if type(installation.id) == "number" then
				local id = string.format("%d", installation.id)
				local repositories, status =
					all_pages("/user/installations/" .. id .. "/repositories", "repositories")
				if repositories == nil then
					error(
						"GitHub answered "
							.. tostring(status)
							.. " for the repositories of installation "
							.. id,
						0
					)
				end
				append_repos(found, repositories)
			end
		end
	else
		local repositories, status = all_pages("/user/repos?sort=pushed", nil)
		if repositories == nil then
			error("GitHub answered " .. tostring(status) .. " for your repositories", 0)
		end
		append_repos(found, repositories)
	end
	-- One of each, the first found of a name, the most recently pushed
	-- first.
	local seen, unique = {}, {}
	for at, repo in ipairs(found) do
		if not seen[repo.name] then
			seen[repo.name] = true
			table.insert(unique, { at = at, repo = repo })
		end
	end
	table.sort(unique, function(a, b)
		if a.repo.pushed_at ~= b.repo.pushed_at then
			return a.repo.pushed_at > b.repo.pushed_at
		end
		if a.repo.name ~= b.repo.name then
			return a.repo.name < b.repo.name
		end
		return a.at < b.at
	end)
	local sorted = {}
	for _, item in ipairs(unique) do
		table.insert(sorted, item.repo)
	end
	return sorted
end

-- Whether the sign-in can push to `full_name`.
function github.can_push(full_name)
	local status, value = api("GET", "/repos/" .. full_name)
	if status == 403 or status == 404 then
		return false
	elseif status == 401 then
		error("GitHub did not accept the token.", 0)
	elseif status < 200 or status >= 300 then
		error("GitHub answered " .. tostring(status) .. " for " .. full_name, 0)
	end
	-- The person's own right first: `permissions` is theirs, not the app's.
	if not (type(value) == "table" and type(value.permissions) == "table" and value.permissions.push == true) then
		return false
	end
	local writes, inst_status = github.app_writes(full_name)
	-- Personal access tokens get 403 on `/user/installations`; their push right
	-- is already verified on `/repos/{full_name}` above.
	if inst_status == 403 then
		return true
	end
	return writes
end

-- Whether one of the app's installations reaches `full_name` and may
-- write its contents: what a push through the sign-in needs, as the
-- token is the app's on the person's behalf.
function github.app_writes(full_name)
	local installations, status = all_pages("/user/installations", "installations")
	if installations == nil then
		return false, status
	end
	for _, installation in ipairs(installations) do
		local permissions = type(installation.permissions) == "table" and installation.permissions or {}
		if permissions.contents == "write" and type(installation.id) == "number" then
			local id = string.format("%d", installation.id)
			local repositories = all_pages("/user/installations/" .. id .. "/repositories", "repositories") or {}
			for _, repo in ipairs(repositories) do
				if repo.full_name == full_name then
					return true
				end
			end
		end
	end
	return false
end

-- Why a push to `full_name` is refused, when GitHub refuses it (403):
-- the sign-in is the app's, which pushes only where it is installed and
-- may write.
function github.push_refused(full_name)
	return "GitHub refused the push to "
		.. full_name
		.. ": heiko signs in through its GitHub app, which pushes only to repositories it is installed on with read and write access to their contents. Add "
		.. full_name
		.. " to the app, or give it write access, at "
		.. github.install_url()
end

-- A request that must succeed: its answer, or why GitHub would not `what`.
local function expect(method, path, body, what)
	local status, value = api(method, path, body)
	if status >= 200 and status < 300 then
		return value
	end
	local message = str_field(value, "message", "no reason given")
	if status == 403 or status == 404 then
		error(
			"GitHub refused to "
				.. what
				.. " ("
				.. tostring(status)
				.. ": "
				.. message
				.. "). heiko's app needs contents and pull requests write access to the repository.",
			0
		)
	end
	error("GitHub could not " .. what .. " (" .. tostring(status) .. ": " .. message .. ")", 0)
end

-- The host assigns a different branch to each change. Keep a marker in
-- the submitted body even if the reviewer edits the visible description.
local function marker(pull)
	return "<!-- heiko:publication " .. pull.head .. "@" .. required(pull.expected_head, "pushed commit") .. " -->"
end

-- Accept only the target this session pushed. An identically named
-- branch in a fork can never stand in for that target.
local function verify_target(value, repository, branch, target, sha)
	local head, base = value.head, value.base
	local repo = string.lower(repository)
	if type(head) ~= "table" or type(base) ~= "table"
		or head.ref ~= required(branch, "branch") or base.ref ~= required(target, "base")
		or string.lower(str_field(head.repo, "full_name", "")) ~= repo
		or string.lower(str_field(base.repo, "full_name", "")) ~= repo then
		error("GitHub returned a different pull request target", 0)
	end
	if head.sha ~= required(sha, "pushed commit") then
		error("The pull request branch moved after the push", 0)
	end
end

local function receipt(pull, value)
	local number = item_number(value.number)
	local url = required(value.html_url, "pull request URL")
	verify_target(value, pull.repo, pull.head, pull.base, pull.expected_head)
	return { number = number, url = url }
end

-- Recovery runs after the push has been recorded. Include closed and
-- merged PRs so a lost response cannot cause a second creation.
function github.find_pull(pull)
	local owner = string.match(pull.repo, "^([^/]+)/")
	local path = "/repos/" .. pull.repo
	local query = form({ { "state", "all" }, { "head", owner .. ":" .. pull.head }, { "base", pull.base } })
	local results = expect("GET", path .. "/pulls?" .. query .. "&per_page=2", nil, "look up the pull request")
	if not heiko.values.is_array(results) or #results > 1 then
		error("Cannot identify a unique pull request for the pushed branch", 0)
	end
	if #results == 1 then
		if not string.find(str_field(results[1], "body", ""), marker(pull), 1, true) then
			error("The existing pull request lacks this publication's marker", 0)
		end
		return receipt(pull, results[1])
	end
	local ref = expect("GET", path .. "/git/ref/heads/" .. pull.head, nil, "check the pushed branch")
	if ref.ref ~= "refs/heads/" .. pull.head or str_field(ref.object, "sha", nil) ~= required(pull.expected_head, "pushed commit") then
		error("The branch moved after the push", 0)
	end
	return json.null
end

-- Opens a pull request, and asks its reviewers for reviews: its number and
-- page.
function github.open_pull(pull)
	local value = expect("POST", "/repos/" .. pull.repo .. "/pulls", {
		title = pull.title,
		body = pull.body .. "\n\n" .. marker(pull),
		head = pull.head,
		base = pull.base,
		draft = pull.draft == true,
	}, "open the pull request")
	local opened = receipt(pull, value)
	local reviewers = pull.reviewers or {}
	if #reviewers > 0 then
		-- Requesting reviewers is best-effort once POST /pulls has created the PR:
		-- a 422/403 here must never discard an already-opened pull request.
		pcall(
			expect,
			"POST",
			pull_path(pull.repo, opened.number, "/requested_reviewers"),
			{ reviewers = reviewers },
			"ask for reviews"
		)
	end
	return opened
end

-- How the check runs on `commit` stand: "none", "failed", "passed" or
-- "running".
function github.checks(repo, commit, strict)
	local runs, status = all_pages("/repos/" .. repo .. "/commits/" .. commit .. "/check-runs", "check_runs", strict)
	if runs == nil then
		error("GitHub answered " .. tostring(status) .. " for the checks", 0)
	end
	if #runs == 0 then
		return "none"
	end
	local failed, done = false, true
	for _, run in ipairs(runs) do
		local conclusion = run.conclusion
		if strict and (run.head_sha ~= commit or (run.status == "completed"
			and conclusion ~= "success" and conclusion ~= "neutral" and conclusion ~= "skipped")) then
			return "failed"
		end
		if
			conclusion == "failure"
			or conclusion == "timed_out"
			or conclusion == "cancelled"
			or conclusion == "action_required"
			-- A stale run never finished in time: it did not pass.
			or conclusion == "stale"
		then
			failed = true
		end
		if run.status ~= "completed" then
			done = false
		end
	end
	if failed then
		return "failed"
	elseif done then
		return "passed"
	end
	return "running"
end

-- Commit statuses and check runs are separate on GitHub. The combined
-- state covers all status pages, even when the response lists only one.
local function merge_checks(repo, sha)
	local checks = github.checks(repo, sha, true)
	if checks == "failed" or checks == "running" then
		return checks
	end
	local status, result = api("GET", "/repos/" .. repo .. "/commits/" .. sha .. "/status")
	if status ~= 200 or type(result) ~= "table" or result.sha ~= sha
		or not heiko.values.is_array(result.statuses)
		or type(result.total_count) ~= "number" or result.total_count % 1 ~= 0
		or result.total_count < #result.statuses then
		return "failed"
	end
	if result.total_count == 0 and result.state == "pending" then
		return checks
	end
	if #result.statuses == 0 or result.state ~= "success" then
		return if result.state == "pending" then "running" else "failed"
	end
	for _, entry in ipairs(result.statuses) do
		if entry.state ~= "success" then
			return "failed"
		end
	end
	return "passed"
end

local function can_approve(repo, login)
	if not string.match(login, "^[%w_%-]+$") then
		return false
	end
	local path = "/repos/" .. repo .. "/collaborators/" .. login .. "/permission"
	local status, result = api("GET", path)
	if status ~= 200 or type(result) ~= "table" or string.lower(str_field(result.user, "login", "")) ~= login then
		return false
	end
	return result.permission == "write" or result.permission == "maintain" or result.permission == "admin"
end

-- Keep only each reviewer's last verdict. An approval for an older push
-- cannot authorize a merge, and a request for changes still blocks it.
local function review_standing(repo, number, pull, expected)
	local strict = expected ~= nil
	local reviews, status = all_pages(pull_path(repo, number, "/reviews"), nil, strict)
	if reviews == nil then
		if status == 404 or status == 403 then
			return "none"
		end
		error("GitHub answered " .. tostring(status) .. " for the pull request reviews", 0)
	end
	local latest = {}
	for _, r in ipairs(reviews) do
		local login = str_field(r.user, "login", nil)
		local state = r.state
		if state == "APPROVED" or state == "CHANGES_REQUESTED" or state == "DISMISSED" then
			if login and string.find(login, "%S") then
				latest[string.lower(login)] = r
			elseif strict then
				return "none"
			end
		elseif strict and state ~= "COMMENTED" then
			return "pending"
		end
	end
	for _, review in pairs(latest) do
		if review.state == "CHANGES_REQUESTED" then
			return "changes_requested"
		end
	end
	local requested = pull.requested_reviewers
	if type(requested) == "table" and #requested > 0 then
		return "pending"
	end
	local author
	if strict then
		if not heiko.values.is_array(requested) or not heiko.values.is_array(pull.requested_teams)
			or #pull.requested_teams > 0 then
			return "pending"
		end
		author = string.lower(required(str_field(pull.user, "login", nil), "pull request author"))
	end
	for login, review in pairs(latest) do
		if review.state == "APPROVED" and (not strict or
			(review.commit_id == expected.sha and login ~= author and can_approve(repo, login))) then
			return "approved"
		end
	end
	return "none"
end

-- Live state, head SHA, mergeability, review standing, and checks of a pull
-- request (ADR 0077).
function github.pull_status(repo, number, expected)
	local value = expect("GET", pull_path(repo, number), nil, "read the pull request")
	if value.number ~= number
		or (value.state ~= "open" and value.state ~= "closed")
		or type(value.merged) ~= "boolean"
		or type(value.draft) ~= "boolean"
	then
		error("Invalid pull request status", 0)
	end
	if expected ~= nil then
		verify_target(value, repo, expected.branch, expected.base, expected.sha)
	end
	local state = if value.merged then "merged" elseif value.state == "closed" then "closed" elseif value.draft then "draft" else "open"
	local head_sha = required(str_field(value.head, "sha", nil), "pull request head")
	local mergeable = if type(value.mergeable) == "boolean" then value.mergeable else json.null
	local review = "none"
	local checks = "none"
	if state == "open" or state == "draft" then
		review = review_standing(repo, number, value, expected)
		checks = if expected then merge_checks(repo, head_sha) else github.checks(repo, head_sha)
	end
	return {
		state = state,
		head_sha = head_sha,
		mergeable = mergeable,
		review = review,
		checks = checks,
	}
end

-- Merges pull request `number` guarded by `sha` using `method` ("squash",
-- "merge", or "rebase").
function github.merge_pull(repo, number, sha, method)
	local body = { merge_method = method or "squash", sha = required(sha, "expected pull request head") }
	local value = expect("PUT", pull_path(repo, number, "/merge"), body, "merge the pull request")
	if value.merged ~= true then
		error(str_field(value, "message", "GitHub did not confirm the merge"), 0)
	end
	return { sha = required(value.sha, "merge commit") }
end

-- Fetches an issue from GitHub (`owner/repo#number`) for optional GitHub Issue
-- linking (ADR 0077).
function github.fetch_issue(repo, number)
	local item = repo .. "/issues/" .. string.format("%d", item_number(number))
	local value = expect("GET", "/repos/" .. item, nil, "read the issue")
	-- GitHub also serves pull requests through the issues endpoint.
	if value.pull_request ~= nil then
		error("This number identifies a pull request", 0)
	end
	if value.number ~= number or (value.state ~= "open" and value.state ~= "closed") then
		error("Invalid GitHub issue", 0)
	end
	return {
		number = number,
		title = required(value.title, "issue title"),
		body = str_field(value, "body", ""),
		state = value.state,
		url = "https://github.com/" .. item,
	}
end

return github
