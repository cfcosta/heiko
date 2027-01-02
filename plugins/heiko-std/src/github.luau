-- `heiko.github`: GitHub REST, GraphQL, pagination, log downloads, pure
-- helpers, and a shared fake GitHub for tests (ADR 0095).
--
-- Network calls require `uses.github = true` in the plugin declaration;
-- the host injects `heiko-github`'s token to `api.github.com` only, caches
-- ETags (`304 Not Modified`), and coordinates primary/secondary rate limits.

return function(heiko)
local github = {}
heiko.github = github

-- Items per page of a GitHub list: its maximum.
github.PER_PAGE = 100

-- Default safety cap on pagination loops.
github.MAX_PAGES = 50

-- RFC 3986 / `application/x-www-form-urlencoded` encoding for one value.
function github.encode(value)
	return (
		string.gsub(tostring(value), "[^A-Za-z0-9%-_%.~]", function(char)
			return string.format("%%%02X", string.byte(char))
		end)
	)
end

-- Encodes a key/value table as a deterministic sorted query string, skipping
-- `nil` values.
function github.encode_query(params)
	if type(params) ~= "table" then
		return ""
	end
	local keys = heiko.values.sorted_keys(params)
	local parts = {}
	for _, key in ipairs(keys) do
		local val = params[key]
		if val ~= nil and val ~= json.null then
			table.insert(parts, github.encode(key) .. "=" .. github.encode(val))
		end
	end
	return table.concat(parts, "&")
end

-- Extracts the relative API path+query of `rel="next"` from an RFC 5988 `Link`
-- header, or `nil` when there is no next page.
function github.next_link(link_header)
	if type(link_header) ~= "string" or link_header == "" then
		return nil
	end
	for part in string.gmatch(link_header, "[^,]+") do
		if string.find(part, 'rel%s*=%s*"next"') or string.find(part, "rel%s*=%s*next") then
			local url = string.match(part, "<%s*([^>%s]+)%s*>")
			if type(url) == "string" then
				local relative = string.match(url, "^https?://[^/]+(/.*)$")
				if relative then
					return relative
				end
				if string.sub(url, 1, 1) == "/" then
					return url
				end
			end
		end
	end
	return nil
end

-- Parses a GitHub issue or PR reference: `"owner/repo#42"`, `"repo#42"`,
-- `"#42"`, or a GitHub URL (`https://github.com/owner/repo/issues/42` or
-- `/pull/42`). Returns `{ repo?, number, kind? }` or `nil`.
function github.parse_ref(text, default_repo)
	if type(text) ~= "string" then
		return nil
	end
	local trimmed = heiko.text.trim(text)
	if trimmed == "" then
		return nil
	end
	-- Full GitHub URL.
	local u_owner, u_repo, u_kind, u_num =
		string.match(trimmed, "^https?://github%.com/([%w%-_%.]+)/([%w%-_%.]+)/(%a+)/(%d+)/?$")
	if u_owner and u_repo and u_num and (u_kind == "issues" or u_kind == "pull") then
		local n = tonumber(u_num)
		if n and n > 0 and n % 1 == 0 then
			return {
				repo = u_owner .. "/" .. u_repo,
				number = n,
				kind = if u_kind == "pull" then "pull" else "issue",
			}
		end
		return nil
	end
	-- `#42`
	local bare = string.match(trimmed, "^#(%d+)$")
	if bare then
		local n = tonumber(bare)
		if n and n > 0 and n % 1 == 0 then
			return { repo = default_repo, number = n }
		end
		return nil
	end
	-- `owner/repo#42` or `repo#42`
	local prefix, num = string.match(trimmed, "^([%w%-_%.]+/[%w%-_%.]+)#(%d+)$")
	if not prefix then
		prefix, num = string.match(trimmed, "^([%w%-_%.]+)#(%d+)$")
	end
	if prefix and num then
		local n = tonumber(num)
		if n and n > 0 and n % 1 == 0 then
			return { repo = prefix, number = n }
		end
	end
	return nil
end

-- Formats `repo` and positive integer `number` as `repo#number`.
function github.format_ref(repo, number)
	if type(repo) ~= "string" or repo == "" then
		error("Expected a non-empty repository name", 0)
	end
	if type(number) ~= "number" or number <= 0 or number % 1 ~= 0 then
		error("Expected a positive item number", 0)
	end
	return repo .. "#" .. string.format("%d", number)
end

-- Extracts `owner/repo` from a GitHub git remote URL (`https://`, `git@`, or
-- `ssh://git@`), or `nil` for non-GitHub URLs.
function github.remote_to_repo(url)
	if type(url) ~= "string" then
		return nil
	end
	local trimmed = heiko.text.trim(url)
	local rest = string.match(trimmed, "^https?://github%.com/(.+)$")
		or string.match(trimmed, "^git@github%.com:(.+)$")
		or string.match(trimmed, "^ssh://git@github%.com/(.+)$")
	if not rest then
		return nil
	end
	rest = string.gsub(rest, "/+$", "")
	rest = string.gsub(rest, "%.git$", "")
	local owner, name = string.match(rest, "^([%w%-_%.]+)/([%w%-_%.]+)$")
	if not owner or not name or owner == "." or owner == ".." or name == "." or name == ".." then
		return nil
	end
	return owner .. "/" .. name
end

-- Parses Markdown task-list items (`- [ ] ...` / `- [x] ...` / `* [X] ...`)
-- from `body`, returning `{ { text, done, line } }`.
function github.parse_tasks(body)
	if type(body) ~= "string" or body == "" then
		return {}
	end
	local tasks = {}
	local lines = heiko.text.lines(body)
	for i, line in ipairs(lines) do
		local mark, text = string.match(line, "^%s*[%-%*%+]%s+%[([ xX])%]%s+(.*)$")
		if mark ~= nil then
			table.insert(tasks, {
				text = heiko.text.trim(text),
				done = mark == "x" or mark == "X",
				line = i,
			})
		end
	end
	return tasks
end

-- Rewrites the 1-based `index`th Markdown task checkbox in `body` to `done`
-- (`true` -> `[x]`, `false` -> `[ ]`), preserving all surrounding text.
-- Returns `(updated_body, true)` or `(body, false)` when `index` is out of range.
function github.toggle_task(body, index, done)
	if type(body) ~= "string" or type(index) ~= "number" or index < 1 or index % 1 ~= 0 then
		return body, false
	end
	local lines = heiko.text.lines(body)
	local seen = 0
	local changed = false
	local replacement = if done then "x" else " "
	for i, line in ipairs(lines) do
		local prefix, _, suffix = string.match(line, "^(%s*[%-%*%+]%s+%[)([ xX])(%]%s+.*)$")
		if prefix ~= nil then
			seen += 1
			if seen == index then
				lines[i] = prefix .. replacement .. suffix
				changed = true
				break
			end
		end
	end
	if not changed then
		return body, false
	end
	return table.concat(lines, "\n"), true
end

-- Sends one GitHub API request through the host-managed transport.
-- Returns `(response, nil)` on HTTP answer, or `(nil, err)` on transport or
-- rate-limit failure. `response` has `{ status, data, body, headers,
-- truncated, cached, rate_limit }`.
function github.rest(method, path, opts)
	opts = opts or {}
	local payload = {
		method = method or "GET",
		path = path,
		query = opts.query,
		headers = opts.headers,
		body = opts.body,
		cache = opts.cache,
		background = opts.background,
		timeout = opts.timeout,
	}
	local ok, answer = heiko.try(heiko.cmd.github.request(payload))
	if not ok then
		return nil, answer
	end
	if type(answer) ~= "table" then
		return nil, "GitHub transport returned a non-table answer"
	end
	if answer.rate_limited == true then
		return nil, answer.error or {
			kind = "rate_limited",
			retry_at = answer.retry_at,
			message = "GitHub rate limit reached",
		}
	end
	return {
		status = answer.status,
		data = answer.json,
		json = answer.json,
		body = answer.body,
		headers = answer.headers or {},
		truncated = answer.truncated == true,
		cached = answer.cached == true,
		rate_limit = answer.rate_limit or {},
	}, nil
end

local function append_page_param(path, per_page, page)
	local join = if string.find(path, "?", 1, true) then "&" else "?"
	return path .. join .. "per_page=" .. tostring(per_page) .. "&page=" .. tostring(page)
end

-- Paginates a GitHub REST list endpoint, following RFC 5988 `Link` `rel="next"`
-- headers when present or stepping `page` until a short page arrives.
-- Returns `(items, nil, meta)` or `(nil, err)`.
function github.pages(path, opts)
	opts = opts or {}
	local per_page = opts.per_page or github.PER_PAGE
	if per_page > github.PER_PAGE then
		per_page = github.PER_PAGE
	elseif per_page < 1 then
		per_page = 1
	end
	local max_pages = opts.max_pages or github.MAX_PAGES
	local limit = opts.limit
	local key = opts.key
	local strict = opts.strict == true

	local items = {}
	local page = 1
	local next_path = nil
	local last_rate_limit = {}
	local truncated = false

	-- Build initial path with any caller query params encoded into path so
	-- subsequent `Link` URLs and page params stay consistent.
	local base_path = path
	if type(opts.query) == "table" then
		local encoded = github.encode_query(opts.query)
		if encoded ~= "" then
			local join = if string.find(base_path, "?", 1, true) then "&" else "?"
			base_path = base_path .. join .. encoded
		end
	end

	while page <= max_pages do
		local req_path = next_path or append_page_param(base_path, per_page, page)
		local res, err = github.rest("GET", req_path, {
			headers = opts.headers,
			cache = opts.cache,
			background = opts.background,
			timeout = opts.timeout,
		})
		if res == nil then
			return nil, err
		end
		last_rate_limit = res.rate_limit or {}
		if res.status ~= 200 then
			return nil, {
				kind = "http_status",
				status = res.status,
				message = (type(res.data) == "table" and type(res.data.message) == "string" and res.data.message)
					or ("GitHub answered " .. tostring(res.status)),
			}
		end

		local list = if key and type(res.data) == "table" then res.data[key] else res.data
		if strict and not heiko.values.is_array(list) then
			return nil, "Invalid GitHub response list"
		end
		if type(list) ~= "table" then
			list = {}
		end

		for _, item in ipairs(list) do
			table.insert(items, item)
			if limit and #items >= limit then
				return items, nil, { pages = page, truncated = true, rate_limit = last_rate_limit }
			end
		end

		local link_header = res.headers and (res.headers["link"] or res.headers["Link"])
		local from_link = github.next_link(link_header)
		if link_header ~= nil then
			if from_link == nil then
				if strict and key and type(res.data) == "table" and res.data.total_count ~= #items then
					return nil, "Incomplete GitHub paginated result"
				end
				return items, nil, { pages = page, truncated = false, rate_limit = last_rate_limit }
			end
			next_path = from_link
		else
			if #list < per_page then
				if strict and key and type(res.data) == "table" and res.data.total_count ~= #items then
					return nil, "Incomplete GitHub paginated result"
				end
				return items, nil, { pages = page, truncated = false, rate_limit = last_rate_limit }
			end
			next_path = nil
		end
		page += 1
	end

	if strict then
		return nil, "Too many pages from GitHub"
	end
	truncated = true
	return items, nil, { pages = max_pages, truncated = truncated, rate_limit = last_rate_limit }
end

-- Executes a GitHub GraphQL query or mutation. Returns `(data, nil)` or
-- `(nil, err)`.
function github.graphql(query, vars, opts)
	opts = opts or {}
	if type(query) ~= "string" or query == "" then
		return nil, "GraphQL query must be a non-empty string"
	end
	local res, err = github.rest("POST", "/graphql", {
		body = { query = query, variables = vars or {} },
		cache = false,
		background = opts.background,
		timeout = opts.timeout,
	})
	if res == nil then
		return nil, err
	end
	if res.status ~= 200 or type(res.data) ~= "table" then
		return nil, {
			kind = "http_status",
			status = res.status,
			message = "GitHub GraphQL answered " .. tostring(res.status),
		}
	end
	if type(res.data.errors) == "table" and #res.data.errors > 0 then
		local messages = {}
		for _, e in ipairs(res.data.errors) do
			if type(e) == "table" and type(e.message) == "string" then
				table.insert(messages, e.message)
			end
		end
		return nil, {
			kind = "graphql",
			errors = res.data.errors,
			message = if #messages > 0 then table.concat(messages, "; ") else "GitHub GraphQL error",
		}
	end
	return res.data.data, nil
end

-- Paginates a Relay-style GraphQL connection (`pageInfo { hasNextPage
-- endCursor }` + `nodes`). `opts.path` is the array of keys leading to the
-- connection inside `data` (e.g. `{ "repository", "issues" }`).
function github.graphql_pages(query, vars, opts)
	opts = opts or {}
	local connection_path = opts.path
	if type(connection_path) ~= "table" or #connection_path == 0 then
		return nil, "`opts.path` must name the GraphQL connection path"
	end
	local cursor_var = opts.cursor_var or "cursor"
	local max_pages = opts.max_pages or 10
	local limit = opts.limit

	local items = {}
	local cursor = if vars then vars[cursor_var] else nil
	local page = 1

	while page <= max_pages do
		local page_vars = heiko.values.shallow_copy(vars or {})
		page_vars[cursor_var] = cursor
		local data, err = github.graphql(query, page_vars, opts)
		if data == nil then
			return nil, err
		end
		local node = data
		for _, segment in ipairs(connection_path) do
			if type(node) ~= "table" then
				node = nil
				break
			end
			node = node[segment]
		end
		if type(node) ~= "table" then
			return nil, "GraphQL connection missing at path"
		end
		local list = node.nodes or node.edges or {}
		for _, item in ipairs(list) do
			table.insert(items, item)
			if limit and #items >= limit then
				return items, nil, { pages = page, truncated = true }
			end
		end
		local info = node.pageInfo
		if type(info) ~= "table" or info.hasNextPage ~= true or type(info.endCursor) ~= "string" then
			return items, nil, { pages = page, truncated = false }
		end
		cursor = info.endCursor
		page += 1
	end

	return items, nil, { pages = max_pages, truncated = true }
end

-- Downloads and tails a GitHub Actions job log via the host transport.
-- Returns `({ text, total_lines, truncated }, nil)` or `(nil, err)`.
function github.download_log(repo, job_id, opts)
	opts = opts or {}
	local ok, answer = heiko.try(heiko.cmd.github.download_log({
		repo = repo,
		job_id = job_id,
		tail_lines = opts.tail_lines,
		timeout = opts.timeout,
	}))
	if not ok then
		return nil, answer
	end
	return answer, nil
end

-- ============================================================================
-- Domain modules: normalized, minimal projections (ADR 0095 Phase 3)
-- ============================================================================

local DEFAULT_LIMIT = 30
local MAX_LIMIT = 100
local MAX_PATCH_BYTES = 16 * 1024

local function str_or(tbl, key, fallback)
	if type(tbl) == "table" and type(tbl[key]) == "string" then
		return tbl[key]
	end
	return fallback
end

local function num_or(tbl, key, fallback)
	if type(tbl) == "table" and type(tbl[key]) == "number" then
		return tbl[key]
	end
	return fallback
end

local function clamp_limit(limit)
	if type(limit) ~= "number" then
		return DEFAULT_LIMIT
	end
	local n = math.floor(limit)
	if n < 1 then
		return 1
	elseif n > MAX_LIMIT then
		return MAX_LIMIT
	end
	return n
end

local function check_repo(repo)
	if type(repo) ~= "string" then
		return nil, "`repo` must be `owner/name`"
	end
	local owner, name = string.match(repo, "^([%w%-_%.]+)/([%w%-_%.]+)$")
	if not owner or not name or owner == "." or owner == ".." or name == "." or name == ".." then
		return nil, "invalid GitHub repository `" .. repo .. "`"
	end
	return repo, nil
end

local function check_id(value, label)
	if type(value) ~= "number" or value <= 0 or value % 1 ~= 0 or value > 9007199254740991 then
		return nil, "`" .. label .. "` must be a positive integer"
	end
	return string.format("%d", value), nil
end

local function request_opts(opts)
	opts = opts or {}
	return {
		cache = opts.cache,
		background = opts.background,
		timeout = opts.timeout,
	}
end

local function api_error(res, fallback)
	local msg = type(res.data) == "table" and type(res.data.message) == "string" and res.data.message or nil
	return {
		kind = "http_status",
		status = res.status,
		message = msg or (fallback .. " (" .. tostring(res.status) .. ")"),
	}
end

local function label_names(raw)
	local out = {}
	if type(raw) == "table" then
		for _, item in ipairs(raw) do
			if type(item) == "string" then
				table.insert(out, item)
			elseif type(item) == "table" and type(item.name) == "string" then
				table.insert(out, item.name)
			end
		end
	end
	return out
end

local function user_logins(raw)
	local out = {}
	if type(raw) == "table" then
		for _, item in ipairs(raw) do
			if type(item) == "string" then
				table.insert(out, item)
			elseif type(item) == "table" and type(item.login) == "string" then
				table.insert(out, item.login)
			end
		end
	end
	return out
end

local function user_login(raw)
	if type(raw) == "table" and type(raw.login) == "string" then
		return raw.login
	end
	return nil
end

local function project_issue(raw)
	return {
		number = num_or(raw, "number", 0),
		title = str_or(raw, "title", ""),
		body = str_or(raw, "body", ""),
		state = str_or(raw, "state", ""),
		state_reason = if type(raw.state_reason) == "string" then raw.state_reason else nil,
		author = user_login(raw.user),
		labels = label_names(raw.labels),
		assignees = user_logins(raw.assignees),
		comments_count = num_or(raw, "comments", 0),
		created_at = str_or(raw, "created_at", ""),
		updated_at = str_or(raw, "updated_at", ""),
		url = str_or(raw, "html_url", ""),
	}
end

local function project_comment(raw)
	return {
		id = num_or(raw, "id", 0),
		author = user_login(raw.user),
		body = str_or(raw, "body", ""),
		created_at = str_or(raw, "created_at", ""),
		updated_at = str_or(raw, "updated_at", ""),
		url = str_or(raw, "html_url", ""),
	}
end

local function project_branch_ref(raw)
	if type(raw) ~= "table" then
		return nil
	end
	return {
		ref = str_or(raw, "ref", ""),
		sha = str_or(raw, "sha", ""),
		repo = if type(raw.repo) == "table" and type(raw.repo.full_name) == "string"
			then raw.repo.full_name
			else nil,
	}
end

local function project_pull(raw)
	local state = if raw.merged == true
		then "merged"
		elseif raw.state == "closed" then "closed"
		elseif raw.draft == true then "draft"
		else str_or(raw, "state", "open")
	return {
		number = num_or(raw, "number", 0),
		title = str_or(raw, "title", ""),
		body = str_or(raw, "body", ""),
		state = state,
		draft = raw.draft == true,
		merged = if type(raw.merged) == "boolean" then raw.merged else nil,
		mergeable = if type(raw.mergeable) == "boolean" then raw.mergeable else nil,
		author = user_login(raw.user),
		head = project_branch_ref(raw.head),
		base = project_branch_ref(raw.base),
		labels = label_names(raw.labels),
		assignees = user_logins(raw.assignees),
		requested_reviewers = user_logins(raw.requested_reviewers),
		created_at = str_or(raw, "created_at", ""),
		updated_at = str_or(raw, "updated_at", ""),
		url = str_or(raw, "html_url", ""),
	}
end

local function project_file(raw)
	local patch = if type(raw.patch) == "string" then raw.patch else nil
	local patch_truncated = false
	if patch and #patch > MAX_PATCH_BYTES then
		patch, patch_truncated = heiko.text.cut_bytes(patch, MAX_PATCH_BYTES)
	end
	return {
		path = str_or(raw, "filename", ""),
		status = str_or(raw, "status", ""),
		additions = num_or(raw, "additions", 0),
		deletions = num_or(raw, "deletions", 0),
		changes = num_or(raw, "changes", 0),
		patch = patch,
		patch_truncated = if patch_truncated then true else nil,
	}
end

local function project_review(raw)
	return {
		id = num_or(raw, "id", 0),
		author = user_login(raw.user),
		state = str_or(raw, "state", ""),
		body = str_or(raw, "body", ""),
		commit_id = str_or(raw, "commit_id", ""),
		submitted_at = str_or(raw, "submitted_at", ""),
	}
end

local function project_workflow(raw)
	return {
		id = num_or(raw, "id", 0),
		name = str_or(raw, "name", ""),
		path = str_or(raw, "path", ""),
		state = str_or(raw, "state", ""),
		url = str_or(raw, "html_url", ""),
	}
end

local function project_run(raw)
	return {
		id = num_or(raw, "id", 0),
		name = str_or(raw, "name", ""),
		workflow_id = num_or(raw, "workflow_id", 0),
		run_number = num_or(raw, "run_number", 0),
		branch = str_or(raw, "head_branch", ""),
		sha = str_or(raw, "head_sha", ""),
		event = str_or(raw, "event", ""),
		status = str_or(raw, "status", ""),
		conclusion = if type(raw.conclusion) == "string" then raw.conclusion else nil,
		actor = user_login(raw.actor),
		created_at = str_or(raw, "created_at", ""),
		updated_at = str_or(raw, "updated_at", ""),
		url = str_or(raw, "html_url", ""),
	}
end

local function project_job(raw)
	local steps = {}
	if type(raw.steps) == "table" then
		for _, step in ipairs(raw.steps) do
			if type(step) == "table" then
				table.insert(steps, {
					name = str_or(step, "name", ""),
					number = num_or(step, "number", 0),
					status = str_or(step, "status", ""),
					conclusion = if type(step.conclusion) == "string" then step.conclusion else nil,
				})
			end
		end
	end
	return {
		id = num_or(raw, "id", 0),
		run_id = num_or(raw, "run_id", 0),
		name = str_or(raw, "name", ""),
		status = str_or(raw, "status", ""),
		conclusion = if type(raw.conclusion) == "string" then raw.conclusion else nil,
		started_at = str_or(raw, "started_at", ""),
		completed_at = if type(raw.completed_at) == "string" then raw.completed_at else nil,
		url = str_or(raw, "html_url", ""),
		steps = steps,
	}
end

local function project_release(raw)
	return {
		id = num_or(raw, "id", 0),
		tag = str_or(raw, "tag_name", ""),
		name = str_or(raw, "name", ""),
		body = str_or(raw, "body", ""),
		draft = raw.draft == true,
		prerelease = raw.prerelease == true,
		author = user_login(raw.author),
		published_at = str_or(raw, "published_at", ""),
		url = str_or(raw, "html_url", ""),
	}
end

local function project_commit(raw)
	local inner = if type(raw.commit) == "table" then raw.commit else {}
	local author_info = if type(inner.author) == "table" then inner.author else {}
	return {
		sha = str_or(raw, "sha", ""),
		message = str_or(inner, "message", ""),
		author = user_login(raw.author) or str_or(author_info, "name", ""),
		date = str_or(author_info, "date", ""),
		url = str_or(raw, "html_url", ""),
	}
end

local function project_repo(raw)
	local topics = {}
	if type(raw.topics) == "table" then
		for _, topic in ipairs(raw.topics) do
			if type(topic) == "string" then
				table.insert(topics, topic)
			end
		end
	end
	return {
		full_name = str_or(raw, "full_name", ""),
		description = str_or(raw, "description", ""),
		default_branch = str_or(raw, "default_branch", "main"),
		private = raw.private == true,
		archived = raw.archived == true,
		topics = topics,
		stars = num_or(raw, "stargazers_count", 0),
		open_issues = num_or(raw, "open_issues_count", 0),
		pushed_at = str_or(raw, "pushed_at", ""),
		url = str_or(raw, "html_url", ""),
	}
end

-- ----------------------------------------------------------------------------
-- heiko.github.issues
-- ----------------------------------------------------------------------------

local issues = {}
github.issues = issues

function issues.list(repo, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	opts = opts or {}
	local limit = clamp_limit(opts.limit)
	local query = {
		state = opts.state or "open",
		assignee = opts.assignee,
		creator = opts.creator,
		since = opts.since,
		sort = opts.sort,
		direction = opts.direction,
	}
	if type(opts.labels) == "table" then
		if #opts.labels > 0 then
			query.labels = table.concat(opts.labels, ",")
		end
	elseif type(opts.labels) == "string" and opts.labels ~= "" then
		query.labels = opts.labels
	end
	local raw, err = github.pages("/repos/" .. valid .. "/issues", {
		query = query,
		per_page = math.min(limit, github.PER_PAGE),
		max_pages = 3,
		limit = limit * 2, -- account for PRs returned by /issues
		cache = opts.cache,
		background = opts.background,
		timeout = opts.timeout,
	})
	if raw == nil then
		return nil, err
	end
	local out = {}
	for _, item in ipairs(raw) do
		if type(item) == "table" and item.pull_request == nil then
			table.insert(out, project_issue(item))
			if #out >= limit then
				break
			end
		end
	end
	return out, nil
end

function issues.get(repo, number, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	local num, nerr = check_id(number, "number")
	if not num then
		return nil, nerr
	end
	local res, err = github.rest("GET", "/repos/" .. valid .. "/issues/" .. num, request_opts(opts))
	if res == nil then
		return nil, err
	end
	if res.status ~= 200 or type(res.data) ~= "table" then
		return nil, api_error(res, "GitHub could not read issue #" .. num)
	end
	if res.data.pull_request ~= nil then
		return nil, "This number identifies a pull request"
	end
	return project_issue(res.data), nil
end

function issues.comments(repo, number, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	local num, nerr = check_id(number, "number")
	if not num then
		return nil, nerr
	end
	opts = opts or {}
	local limit = clamp_limit(opts.limit)
	local raw, err = github.pages("/repos/" .. valid .. "/issues/" .. num .. "/comments", {
		query = { since = opts.since },
		per_page = limit,
		max_pages = 3,
		limit = limit,
		cache = opts.cache,
		background = opts.background,
		timeout = opts.timeout,
	})
	if raw == nil then
		return nil, err
	end
	local out = {}
	for _, item in ipairs(raw) do
		if type(item) == "table" then
			table.insert(out, project_comment(item))
		end
	end
	return out, nil
end

function issues.create(repo, spec)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	if type(spec) ~= "table" or type(spec.title) ~= "string" or heiko.text.blank(spec.title) then
		return nil, "`title` must be a non-empty string"
	end
	local body = {
		title = spec.title,
		body = spec.body,
		labels = spec.labels,
		assignees = spec.assignees,
	}
	local res, err = github.rest("POST", "/repos/" .. valid .. "/issues", { body = body, cache = false })
	if res == nil then
		return nil, err
	end
	if res.status < 200 or res.status >= 300 or type(res.data) ~= "table" then
		return nil, api_error(res, "GitHub could not create the issue")
	end
	return project_issue(res.data), nil
end

function issues.update(repo, number, patch)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	local num, nerr = check_id(number, "number")
	if not num then
		return nil, nerr
	end
	if type(patch) ~= "table" then
		return nil, "`patch` must be a table"
	end
	local res, err = github.rest("PATCH", "/repos/" .. valid .. "/issues/" .. num, {
		body = {
			title = patch.title,
			body = patch.body,
			state = patch.state,
			state_reason = patch.state_reason,
			labels = patch.labels,
			assignees = patch.assignees,
		},
		cache = false,
	})
	if res == nil then
		return nil, err
	end
	if res.status < 200 or res.status >= 300 or type(res.data) ~= "table" then
		return nil, api_error(res, "GitHub could not update issue #" .. num)
	end
	return project_issue(res.data), nil
end

function issues.comment(repo, number, body)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	local num, nerr = check_id(number, "number")
	if not num then
		return nil, nerr
	end
	if type(body) ~= "string" or heiko.text.blank(body) then
		return nil, "comment body must be a non-empty string"
	end
	local res, err = github.rest("POST", "/repos/" .. valid .. "/issues/" .. num .. "/comments", {
		body = { body = body },
		cache = false,
	})
	if res == nil then
		return nil, err
	end
	if res.status < 200 or res.status >= 300 or type(res.data) ~= "table" then
		return nil, api_error(res, "GitHub could not post comment on #" .. num)
	end
	return project_comment(res.data), nil
end

function issues.add_labels(repo, number, labels)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	local num, nerr = check_id(number, "number")
	if not num then
		return nil, nerr
	end
	if type(labels) ~= "table" or #labels == 0 then
		return nil, "`labels` must be a non-empty list of strings"
	end
	local res, err = github.rest("POST", "/repos/" .. valid .. "/issues/" .. num .. "/labels", {
		body = { labels = labels },
		cache = false,
	})
	if res == nil then
		return nil, err
	end
	if res.status < 200 or res.status >= 300 then
		return nil, api_error(res, "GitHub could not add labels to #" .. num)
	end
	return label_names(res.data), nil
end

function issues.remove_label(repo, number, label)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	local num, nerr = check_id(number, "number")
	if not num then
		return nil, nerr
	end
	if type(label) ~= "string" or label == "" then
		return nil, "`label` must be a non-empty string"
	end
	local res, err = github.rest(
		"DELETE",
		"/repos/" .. valid .. "/issues/" .. num .. "/labels/" .. github.encode(label),
		{ cache = false }
	)
	if res == nil then
		return nil, err
	end
	if res.status < 200 or res.status >= 300 then
		return nil, api_error(res, "GitHub could not remove label from #" .. num)
	end
	return label_names(res.data), nil
end

function issues.close(repo, number, opts)
	opts = opts or {}
	if type(opts.comment) == "string" and not heiko.text.blank(opts.comment) then
		local _, cerr = issues.comment(repo, number, opts.comment)
		if cerr ~= nil then
			return nil, cerr
		end
	end
	return issues.update(repo, number, {
		state = "closed",
		state_reason = opts.reason or "completed",
	})
end

-- ----------------------------------------------------------------------------
-- heiko.github.pulls
-- ----------------------------------------------------------------------------

local pulls = {}
github.pulls = pulls

function pulls.list(repo, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	opts = opts or {}
	local limit = clamp_limit(opts.limit)
	local raw, err = github.pages("/repos/" .. valid .. "/pulls", {
		query = {
			state = opts.state or "open",
			head = opts.head,
			base = opts.base,
			sort = opts.sort,
			direction = opts.direction,
		},
		per_page = limit,
		max_pages = 3,
		limit = limit,
		cache = opts.cache,
		background = opts.background,
		timeout = opts.timeout,
	})
	if raw == nil then
		return nil, err
	end
	local out = {}
	for _, item in ipairs(raw) do
		if type(item) == "table" then
			table.insert(out, project_pull(item))
		end
	end
	return out, nil
end

function pulls.get(repo, number, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	local num, nerr = check_id(number, "number")
	if not num then
		return nil, nerr
	end
	local res, err = github.rest("GET", "/repos/" .. valid .. "/pulls/" .. num, request_opts(opts))
	if res == nil then
		return nil, err
	end
	if res.status ~= 200 or type(res.data) ~= "table" then
		return nil, api_error(res, "GitHub could not read pull request #" .. num)
	end
	return project_pull(res.data), nil
end

function pulls.files(repo, number, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	local num, nerr = check_id(number, "number")
	if not num then
		return nil, nerr
	end
	opts = opts or {}
	local limit = clamp_limit(opts.limit)
	local raw, err = github.pages("/repos/" .. valid .. "/pulls/" .. num .. "/files", {
		per_page = limit,
		max_pages = 3,
		limit = limit,
		cache = opts.cache,
		background = opts.background,
		timeout = opts.timeout,
	})
	if raw == nil then
		return nil, err
	end
	local out = {}
	for _, item in ipairs(raw) do
		if type(item) == "table" then
			table.insert(out, project_file(item))
		end
	end
	return out, nil
end

function pulls.reviews(repo, number, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	local num, nerr = check_id(number, "number")
	if not num then
		return nil, nerr
	end
	opts = opts or {}
	local limit = clamp_limit(opts.limit)
	local raw, err = github.pages("/repos/" .. valid .. "/pulls/" .. num .. "/reviews", {
		per_page = limit,
		max_pages = 3,
		limit = limit,
		cache = opts.cache,
		background = opts.background,
		timeout = opts.timeout,
	})
	if raw == nil then
		return nil, err
	end
	local out = {}
	for _, item in ipairs(raw) do
		if type(item) == "table" then
			table.insert(out, project_review(item))
		end
	end
	return out, nil
end

function pulls.comments(repo, number, opts)
	return issues.comments(repo, number, opts)
end

function pulls.comment(repo, number, body)
	return issues.comment(repo, number, body)
end

-- ----------------------------------------------------------------------------
-- heiko.github.actions
-- ----------------------------------------------------------------------------

local actions = {}
github.actions = actions

function actions.workflows(repo, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	opts = opts or {}
	local limit = clamp_limit(opts.limit)
	local raw, err = github.pages("/repos/" .. valid .. "/actions/workflows", {
		key = "workflows",
		per_page = limit,
		max_pages = 3,
		limit = limit,
		cache = opts.cache,
		background = opts.background,
		timeout = opts.timeout,
	})
	if raw == nil then
		return nil, err
	end
	local out = {}
	for _, item in ipairs(raw) do
		if type(item) == "table" then
			table.insert(out, project_workflow(item))
		end
	end
	return out, nil
end

function actions.runs(repo, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	opts = opts or {}
	local limit = clamp_limit(opts.limit)
	local path = if type(opts.workflow) == "string" and opts.workflow ~= ""
		then "/repos/" .. valid .. "/actions/workflows/" .. github.encode(opts.workflow) .. "/runs"
		elseif type(opts.workflow) == "number" then "/repos/"
			.. valid
			.. "/actions/workflows/"
			.. string.format("%d", opts.workflow)
			.. "/runs"
		else "/repos/" .. valid .. "/actions/runs"
	local raw, err = github.pages(path, {
		key = "workflow_runs",
		query = {
			branch = opts.branch,
			event = opts.event,
			status = opts.status,
			actor = opts.actor,
		},
		per_page = limit,
		max_pages = 3,
		limit = limit,
		cache = opts.cache,
		background = opts.background,
		timeout = opts.timeout,
	})
	if raw == nil then
		return nil, err
	end
	local out = {}
	for _, item in ipairs(raw) do
		if type(item) == "table" then
			table.insert(out, project_run(item))
		end
	end
	return out, nil
end

function actions.run(repo, run_id, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	local id, ierr = check_id(run_id, "run_id")
	if not id then
		return nil, ierr
	end
	local res, err = github.rest("GET", "/repos/" .. valid .. "/actions/runs/" .. id, request_opts(opts))
	if res == nil then
		return nil, err
	end
	if res.status ~= 200 or type(res.data) ~= "table" then
		return nil, api_error(res, "GitHub could not read workflow run " .. id)
	end
	return project_run(res.data), nil
end

function actions.jobs(repo, run_id, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	local id, ierr = check_id(run_id, "run_id")
	if not id then
		return nil, ierr
	end
	opts = opts or {}
	local limit = clamp_limit(opts.limit)
	local raw, err = github.pages("/repos/" .. valid .. "/actions/runs/" .. id .. "/jobs", {
		key = "jobs",
		query = { filter = opts.filter },
		per_page = limit,
		max_pages = 3,
		limit = limit,
		cache = opts.cache,
		background = opts.background,
		timeout = opts.timeout,
	})
	if raw == nil then
		return nil, err
	end
	local out = {}
	for _, item in ipairs(raw) do
		if type(item) == "table" then
			table.insert(out, project_job(item))
		end
	end
	return out, nil
end

function actions.job_logs(repo, job_id, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	local _, ierr = check_id(job_id, "job_id")
	if ierr then
		return nil, ierr
	end
	return github.download_log(valid, job_id, opts)
end

local function is_failed_conclusion(conclusion)
	return conclusion == "failure" or conclusion == "timed_out" or conclusion == "cancelled"
end

-- Fetches tailed logs for jobs in `run_id` (default: failed jobs only, up to
-- `max_jobs = 5`).
function actions.run_logs(repo, run_id, opts)
	opts = opts or {}
	local failed_only = opts.failed_only ~= false
	local max_jobs = opts.max_jobs or 5
	local jobs, err = actions.jobs(repo, run_id, {
		cache = opts.cache,
		background = opts.background,
		timeout = opts.timeout,
	})
	if jobs == nil then
		return nil, err
	end
	local out = {}
	for _, job in ipairs(jobs) do
		if not failed_only or is_failed_conclusion(job.conclusion) then
			local log, lerr = actions.job_logs(repo, job.id, {
				tail_lines = opts.tail_lines,
				timeout = opts.timeout,
			})
			if log ~= nil then
				table.insert(out, {
					job_id = job.id,
					name = job.name,
					conclusion = job.conclusion,
					text = log.text,
					total_lines = log.total_lines,
					truncated = log.truncated,
				})
			else
				table.insert(out, {
					job_id = job.id,
					name = job.name,
					conclusion = job.conclusion,
					error = tostring(lerr),
				})
			end
			if #out >= max_jobs then
				break
			end
		end
	end
	return out, nil
end

function actions.dispatch(repo, workflow, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	if (type(workflow) ~= "string" or workflow == "") and type(workflow) ~= "number" then
		return nil, "`workflow` must be a workflow filename or numeric id"
	end
	opts = opts or {}
	if type(opts.ref) ~= "string" or heiko.text.blank(opts.ref) then
		return nil, "`opts.ref` must be a branch or tag name"
	end
	local wf = if type(workflow) == "number" then string.format("%d", workflow) else github.encode(workflow)
	local res, err = github.rest("POST", "/repos/" .. valid .. "/actions/workflows/" .. wf .. "/dispatches", {
		body = { ref = opts.ref, inputs = opts.inputs },
		cache = false,
	})
	if res == nil then
		return nil, err
	end
	if res.status < 200 or res.status >= 300 then
		return nil, api_error(res, "GitHub could not dispatch workflow " .. tostring(workflow))
	end
	return { dispatched = true, workflow = workflow, ref = opts.ref }, nil
end

function actions.rerun(repo, run_id, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	local id, ierr = check_id(run_id, "run_id")
	if not id then
		return nil, ierr
	end
	opts = opts or {}
	local suffix = if opts.failed_only == true then "/rerun-failed-jobs" else "/rerun"
	local res, err = github.rest("POST", "/repos/" .. valid .. "/actions/runs/" .. id .. suffix, {
		cache = false,
	})
	if res == nil then
		return nil, err
	end
	if res.status < 200 or res.status >= 300 then
		return nil, api_error(res, "GitHub could not rerun workflow run " .. id)
	end
	return { rerun = true, run_id = run_id, failed_only = opts.failed_only == true }, nil
end

function actions.cancel(repo, run_id)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	local id, ierr = check_id(run_id, "run_id")
	if not id then
		return nil, ierr
	end
	local res, err = github.rest("POST", "/repos/" .. valid .. "/actions/runs/" .. id .. "/cancel", {
		cache = false,
	})
	if res == nil then
		return nil, err
	end
	if res.status < 200 or res.status >= 300 then
		return nil, api_error(res, "GitHub could not cancel workflow run " .. id)
	end
	return { cancelled = true, run_id = run_id }, nil
end

-- ----------------------------------------------------------------------------
-- heiko.github.repos
-- ----------------------------------------------------------------------------

local repos = {}
github.repos = repos

function repos.get(repo, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	local res, err = github.rest("GET", "/repos/" .. valid, request_opts(opts))
	if res == nil then
		return nil, err
	end
	if res.status ~= 200 or type(res.data) ~= "table" then
		return nil, api_error(res, "GitHub could not read repository " .. valid)
	end
	return project_repo(res.data), nil
end

function repos.releases(repo, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	opts = opts or {}
	local limit = clamp_limit(opts.limit)
	local raw, err = github.pages("/repos/" .. valid .. "/releases", {
		per_page = limit,
		max_pages = 3,
		limit = limit,
		cache = opts.cache,
		background = opts.background,
		timeout = opts.timeout,
	})
	if raw == nil then
		return nil, err
	end
	local out = {}
	for _, item in ipairs(raw) do
		if type(item) == "table" then
			table.insert(out, project_release(item))
		end
	end
	return out, nil
end

function repos.commits(repo, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	opts = opts or {}
	local limit = clamp_limit(opts.limit)
	local raw, err = github.pages("/repos/" .. valid .. "/commits", {
		query = {
			sha = opts.sha,
			path = opts.path,
			author = opts.author,
			since = opts.since,
			until_ = nil,
			["until"] = opts["until"],
		},
		per_page = limit,
		max_pages = 3,
		limit = limit,
		cache = opts.cache,
		background = opts.background,
		timeout = opts.timeout,
	})
	if raw == nil then
		return nil, err
	end
	local out = {}
	for _, item in ipairs(raw) do
		if type(item) == "table" then
			table.insert(out, project_commit(item))
		end
	end
	return out, nil
end

function repos.compare(repo, base, head, opts)
	local valid, rerr = check_repo(repo)
	if not valid then
		return nil, rerr
	end
	if type(base) ~= "string" or base == "" or type(head) ~= "string" or head == "" then
		return nil, "`base` and `head` must be non-empty refs"
	end
	local path = "/repos/" .. valid .. "/compare/" .. github.encode(base) .. "..." .. github.encode(head)
	local res, err = github.rest("GET", path, request_opts(opts))
	if res == nil then
		return nil, err
	end
	if res.status ~= 200 or type(res.data) ~= "table" then
		return nil, api_error(res, "GitHub could not compare " .. base .. "..." .. head)
	end
	local commits = {}
	if type(res.data.commits) == "table" then
		for _, c in ipairs(res.data.commits) do
			if type(c) == "table" then
				table.insert(commits, project_commit(c))
			end
		end
	end
	local files = {}
	if type(res.data.files) == "table" then
		for _, f in ipairs(res.data.files) do
			if type(f) == "table" then
				table.insert(files, project_file(f))
			end
		end
	end
	return {
		status = str_or(res.data, "status", ""),
		ahead_by = num_or(res.data, "ahead_by", 0),
		behind_by = num_or(res.data, "behind_by", 0),
		total_commits = num_or(res.data, "total_commits", #commits),
		commits = commits,
		files = files,
		url = str_or(res.data, "html_url", ""),
	}, nil
end

-- ----------------------------------------------------------------------------
-- heiko.github.search
-- ----------------------------------------------------------------------------

local search = {}
github.search = search

function search.issues(query, opts)
	if type(query) ~= "string" or heiko.text.blank(query) then
		return nil, "`query` must be a non-empty string"
	end
	opts = opts or {}
	local limit = clamp_limit(opts.limit)
	local res, err = github.rest("GET", "/search/issues", {
		query = {
			q = query,
			sort = opts.sort,
			order = opts.order,
			per_page = limit,
		},
		cache = opts.cache,
		background = opts.background,
		timeout = opts.timeout,
	})
	if res == nil then
		return nil, err
	end
	if res.status ~= 200 or type(res.data) ~= "table" then
		return nil, api_error(res, "GitHub search failed")
	end
	local items = {}
	if type(res.data.items) == "table" then
		for _, item in ipairs(res.data.items) do
			if type(item) == "table" then
				local repo_url = str_or(item, "repository_url", "")
				local repo_name = string.match(repo_url, "/repos/([^/]+/[^/]+)$")
				table.insert(items, {
					number = num_or(item, "number", 0),
					repo = repo_name,
					is_pull = item.pull_request ~= nil,
					title = str_or(item, "title", ""),
					state = str_or(item, "state", ""),
					author = user_login(item.user),
					labels = label_names(item.labels),
					updated_at = str_or(item, "updated_at", ""),
					url = str_or(item, "html_url", ""),
				})
			end
		end
	end
	return {
		total_count = num_or(res.data, "total_count", #items),
		incomplete = res.data.incomplete_results == true,
		items = items,
	}, nil
end

-- Shared fake GitHub server for Luau tests (`heiko.test.run({ github =
-- gh.handler, github_log = gh.log_handler })`). Supports route overrides,
-- query-param matching, ETags/`304`, rate limits, GraphQL, and job logs.
function github.fake(seed)
	seed = seed or {}
	local routes = seed.routes or {}
	local logs = seed.logs or {}
	local asked = {}
	local graphql_handler = seed.graphql
	local rate_limited_until = seed.rate_limited_until

	local function full_path(request)
		local path = request.path or "/"
		if type(request.query) == "table" then
			local encoded = github.encode_query(request.query)
			if encoded ~= "" then
				local join = if string.find(path, "?", 1, true) then "&" else "?"
				path = path .. join .. encoded
			end
		end
		return path
	end

	local function handler(request)
		local method = string.upper(request.method or "GET")
		local path = full_path(request)
		local key = method .. " " .. path
		table.insert(asked, {
			method = method,
			path = path,
			body = request.body,
			headers = request.headers,
			key = key,
		})

		if rate_limited_until ~= nil then
			return {
				status = 429,
				rate_limited = true,
				retry_at = rate_limited_until,
				error = {
					kind = "rate_limited",
					retry_at = rate_limited_until,
					message = "secondary rate limit (Retry-After)",
				},
			}
		end

		if method == "POST" and path == "/graphql" and type(graphql_handler) == "function" then
			return graphql_handler(request.body, #asked)
		end

		local answer = routes[key]
		if type(answer) == "function" then
			return answer(request, #asked)
		end
		if answer ~= nil then
			return answer
		end

		if method == "GET" and path == "/user" and type(seed.user) == "string" then
			return { status = 200, json = { login = seed.user } }
		end

		return { status = 404, json = { message = "Not Found" } }
	end

	local function log_handler(request)
		local text = logs[request.job_id]
		if type(text) ~= "string" then
			error("GitHub answered 404 for job " .. tostring(request.job_id) .. " logs", 0)
		end
		local lines = heiko.text.lines(text)
		local total = #lines
		local limit = request.tail_lines or 150
		if total <= limit then
			return { text = table.concat(lines, "\n"), total_lines = total, truncated = false }
		end
		local tail = {}
		for i = total - limit + 1, total do
			table.insert(tail, lines[i])
		end
		return { text = table.concat(tail, "\n"), total_lines = total, truncated = true }
	end

	return {
		handler = handler,
		log_handler = log_handler,
		asked = asked,
		set_rate_limit = function(until_unix)
			rate_limited_until = until_unix
		end,
	}
end

end
