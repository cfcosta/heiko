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
