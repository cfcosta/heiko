-- Issues in beads' JSONL (ADR 0048): one issue a line, sorted by id,
-- each line's keys in one order, so the same issues give the same bytes
-- and the file diffs well in git. `import(export(issues))` gives the
-- issues back, every field.
--
-- beads keeps a link on the issue that depends: `blocks` (on what blocks
-- it), `parent-child` (on its epic), `discovered-from` (on what was
-- being worked when it was found) and `related`. "Done when" criteria
-- are its `acceptance_criteria`, a Markdown checklist; what an issue
-- kept in Blocked waits on is its `notes`.
--
-- beads has no board: a column is its `status` (Ready is `open`, In review
-- is `in_progress`, Done is `closed`), and what beads has no word for
-- (the column itself, the maker, the runs, PRs, GitHub issues) is the line's
-- `heiko` key, which beads leaves alone. A file beads wrote has none: a
-- `deferred` issue is Ready, the person made each, and an assignee holds
-- nothing.

local heiko = require("heiko")
local time = require("time")

local beads = {}

local TO_BEADS = { blocks = "blocks", parent = "parent-child", found_while = "discovered-from", related = "related" }
local FROM_BEADS = {}
for ours, theirs in pairs(TO_BEADS) do
	FROM_BEADS[theirs] = ours
end

local function str(value)
	return json.encode(value)
end

-- `fields`, pairs of a key and its JSON text, as an object in that
-- order; a nil text leaves its key out.
local function object(fields)
	local parts = {}
	for _, field in ipairs(fields) do
		if field[2] ~= nil then
			table.insert(parts, str(field[1]) .. ":" .. field[2])
		end
	end
	return "{" .. table.concat(parts, ",") .. "}"
end

local function list(items, each)
	local parts = {}
	for _, item in ipairs(items or {}) do
		table.insert(parts, each(item))
	end
	return "[" .. table.concat(parts, ",") .. "]"
end

local TO_STATUS = { ready = "open", in_progress = "in_progress", in_review = "in_progress", blocked = "blocked", done = "closed" }
local FROM_STATUS = { open = "ready", in_progress = "in_progress", blocked = "blocked", deferred = "ready", closed = "done" }

local function criteria(issue)
	if #(issue.criteria or {}) == 0 then
		return nil
	end
	local lines = {}
	for _, criterion in ipairs(issue.criteria) do
		table.insert(lines, (criterion.done and "- [x] " or "- [ ] ") .. criterion.text)
	end
	return table.concat(lines, "\n")
end

local function line(issue)
	local n = 0
	return object({
		{ "id", str(issue.id) },
		{ "title", str(issue.title) },
		{ "description", str(issue.description or "") },
		{ "acceptance_criteria", criteria(issue) and str(criteria(issue)) },
		{ "notes", issue.blocked and str(issue.blocked) },
		{ "status", str(TO_STATUS[issue.column]) },
		{ "priority", tostring(issue.priority) },
		{ "issue_type", str(issue.type) },
		{ "created_at", str(time.iso(issue.created)) },
		{ "updated_at", str(time.iso(issue.updated)) },
		{ "closed_at", issue.closed and str(time.iso(issue.closed)) },
		{ "close_reason", issue.close_reason and str(issue.close_reason) },
		{ "labels", list(issue.labels, str) },
		{
			"dependencies",
			list(issue.links, function(link)
				return object({
					{ "issue_id", str(issue.id) },
					{ "depends_on_id", str(link.id) },
					{ "type", str(TO_BEADS[link.kind]) },
				})
			end),
		},
		{
			"comments",
			list(issue.comments, function(comment)
				n += 1
				return object({
					{ "id", tostring(n) },
					{ "issue_id", str(issue.id) },
					{ "author", str(comment.by) },
					{ "text", str(comment.text) },
					{ "created_at", str(time.iso(comment.at)) },
				})
			end),
		},
		{
			"heiko",
			object({
				{ "column", str(issue.column) },
				{ "maker", str(issue.maker or "person") },
				{ "made_in", issue.made_in and str(issue.made_in) },
				{ "runs", list(issue.runs, str) },
				{
					"prs",
					#(issue.prs or {}) > 0
						and list(issue.prs, function(pr)
							return object({
								{ "repo", str(pr.repo) },
								{ "number", tostring(pr.number) },
								{ "url", pr.url and str(pr.url) },
								{ "state", pr.state and str(pr.state) },
								{ "checks", pr.checks and str(pr.checks) },
								{ "review", pr.review and str(pr.review) },
							})
						end)
						or nil,
				},
				{
					"github_issues",
					#(issue.github_issues or {}) > 0
						and list(issue.github_issues, function(gh)
							return object({
								{ "repo", str(gh.repo) },
								{ "number", tostring(gh.number) },
								{ "title", gh.title and str(gh.title) },
								{ "url", gh.url and str(gh.url) },
							})
						end)
						or nil,
				},
			}),
		},
	})
end

-- `issues`, by id, as beads' JSONL.
function beads.export(issues)
	local ids = {}
	for id in pairs(issues) do
		table.insert(ids, id)
	end
	table.sort(ids)
	local lines = {}
	for _, id in ipairs(ids) do
		table.insert(lines, line(issues[id]))
	end
	if #lines == 0 then
		return ""
	end
	return table.concat(lines, "\n") .. "\n"
end

local function when(text, what, id)
	local unix = time.parse(text)
	if unix == nil then
		error(id .. ": `" .. what .. "` is not a time: " .. tostring(text), 0)
	end
	return unix
end

local function read_criteria(text)
	local out = {}
	if type(text) ~= "string" or text == "" then
		return out
	end
	for row in string.gmatch(text .. "\n", "(.-)\n") do
		local mark, rest = string.match(row, "^%s*[-*] %[([ xX])%] (.*)$")
		if mark then
			table.insert(out, { text = rest, done = mark ~= " " })
		elseif string.match(row, "%S") then
			table.insert(out, { text = (string.gsub(row, "^%s*[-*] ", "")), done = false })
		end
	end
	return out
end

local TYPES = { bug = true, feature = true, task = true, epic = true, chore = true }

-- beads' JSONL `text` as issues by id; an issue beads tombstoned is left
-- out. Errors name the line that is wrong.
function beads.import(text)
	local issues = {}
	for at, row in ipairs(heiko.text.lines(text)) do
		if string.match(row, "%S") then
			local ok, raw = pcall(json.decode, row)
			if not ok or type(raw) ~= "table" then
				error("line " .. at .. " is not an issue", 0)
			end
			local id = tostring(raw.id or ("line " .. at))
			if raw.status ~= "tombstone" then
				if type(raw.id) ~= "string" or type(raw.title) ~= "string" then
					error("line " .. at .. ": an issue needs its id and title", 0)
				end
				local column = FROM_STATUS[raw.status or "open"]
				if not column then
					error(id .. ": no status `" .. tostring(raw.status) .. "`", 0)
				end
				-- What heiko wrote of it, when it was heiko that wrote the line.
				local ours = type(raw.heiko) == "table" and raw.heiko or {}
				if ours.column ~= nil then
					if TO_STATUS[ours.column] == nil then
						error(id .. ": no column `" .. tostring(ours.column) .. "`", 0)
					end
					column = ours.column
				end
				local kind = raw.issue_type or "task"
				if not TYPES[kind] then
					error(id .. ": no type `" .. tostring(kind) .. "`", 0)
				end
				local issue = {
					id = raw.id,
					title = raw.title,
					description = raw.description or "",
					criteria = array(read_criteria(raw.acceptance_criteria)),
					type = kind,
					priority = math.clamp(math.floor(tonumber(raw.priority) or 2), 0, 4),
					column = column,
					maker = ours.maker == "agent" and "agent" or "person",
					runs = array({}),
					labels = array({}),
					comments = array({}),
					links = array({}),
					created = when(raw.created_at, "created_at", id),
					updated = when(raw.updated_at or raw.created_at, "updated_at", id),
				}
				if type(ours.made_in) == "string" and ours.made_in ~= "" then
					issue.made_in = ours.made_in
				end
				for _, run in ipairs(type(ours.runs) == "table" and ours.runs or {}) do
					table.insert(issue.runs, tostring(run))
				end
				if type(ours.prs) == "table" and #ours.prs > 0 then
					issue.prs = array({})
					for _, pr in ipairs(ours.prs) do
						if type(pr) == "table" and type(pr.repo) == "string" and tonumber(pr.number) then
							table.insert(issue.prs, {
								repo = pr.repo,
								number = math.floor(tonumber(pr.number)),
								url = type(pr.url) == "string" and pr.url or nil,
								state = type(pr.state) == "string" and pr.state or nil,
								checks = type(pr.checks) == "string" and pr.checks or nil,
								review = type(pr.review) == "string" and pr.review or nil,
							})
						end
					end
				end
				if type(ours.github_issues) == "table" and #ours.github_issues > 0 then
					issue.github_issues = array({})
					for _, gh in ipairs(ours.github_issues) do
						if type(gh) == "table" and type(gh.repo) == "string" and tonumber(gh.number) then
							table.insert(issue.github_issues, {
								repo = gh.repo,
								number = math.floor(tonumber(gh.number)),
								title = type(gh.title) == "string" and gh.title or nil,
								url = type(gh.url) == "string" and gh.url or nil,
							})
						end
					end
				end
				if column == "blocked" and type(raw.notes) == "string" and raw.notes ~= "" then
					issue.blocked = raw.notes
				end
				if column == "done" then
					if raw.closed_at then
						issue.closed = when(raw.closed_at, "closed_at", id)
					end
					if raw.close_reason and raw.close_reason ~= "" then
						issue.close_reason = raw.close_reason
					end
				end
				for _, label in ipairs(raw.labels or {}) do
					table.insert(issue.labels, tostring(label))
				end
				for _, dep in ipairs(raw.dependencies or {}) do
					local kind = FROM_BEADS[dep.type or "blocks"]
					if kind and dep.depends_on_id then
						table.insert(issue.links, { id = tostring(dep.depends_on_id), kind = kind })
					end
				end
				for _, comment in ipairs(raw.comments or {}) do
					table.insert(issue.comments, {
						at = when(comment.created_at, "a comment's created_at", id),
						by = tostring(comment.author or ""),
						text = tostring(comment.text or ""),
					})
				end
				issues[issue.id] = issue
			end
		end
	end
	return issues
end

return beads
