-- Pull request draft composition policy (ADR 0023, ADR 0070): branch name,
-- title normalization, test-count extraction, summary, and body template.
local heiko = require("heiko")

local M = {}

local MAX_TITLE_CHARS = 72

-- A pull request's title from the run's prompt: its first line, up to 72
-- characters total (71 + `…` when cut), no trailing periods, and an upper-case
-- ASCII first letter (default `"Changes from heiko"` when empty).
function M.pr_title(prompt: string): string
	local line = heiko.text.trim(heiko.text.first_line(prompt))
	local _, truncated = heiko.text.prefix(line, MAX_TITLE_CHARS)
	local title = line
	if truncated then
		local head = heiko.text.prefix(line, MAX_TITLE_CHARS - 1)
		title = heiko.text.trim_end(head) .. "…"
	end
	title = (string.gsub(title, "%.+$", ""))
	if title == "" then
		return "Changes from heiko"
	end
	local first = string.byte(title, 1)
	if first and first >= 97 and first <= 122 then
		return string.char(first - 32) .. string.sub(title, 2)
	end
	return title
end

-- The count written as a word of `words` at `i`, its punctuation
-- aside, or nil.
local function count_at(words, i)
	local digits = (string.gsub(words[i] or "", "^[^0-9]+", ""))
	digits = (string.gsub(digits, "[^0-9]+$", ""))
	if digits == "" or not string.match(digits, "^[0-9]+$") then
		return nil
	end
	local count = tonumber(digits)
	if count == nil or count > 4294967295 then
		return nil
	end
	return math.floor(count)
end

-- `"14 tests passed"`, from an answer that says how many passed, and
-- `"14 tests passed, 4 new"` when it says how many of them are new
-- right after (`14 passed, 4 new`).
function M.tests_passed(answer: string): string?
	local words = {}
	for word in string.gmatch(answer, "%S+") do
		table.insert(words, word)
	end
	for i = 1, #words - 1 do
		local count = count_at(words, i)
		if count ~= nil and string.sub(words[i + 1], 1, 6) == "passed" then
			local said = tostring(count) .. " tests passed"
			local new = count_at(words, i + 2)
			if new ~= nil and string.sub(words[i + 3] or "", 1, 3) == "new" then
				said = said .. ", " .. tostring(new) .. " new"
			end
			return said
		end
	end
	return nil
end

-- Composes the full `heiko.pr-draft` output from the host's input table.
function M.compose(input: { [string]: any }): { [string]: any }
	local prompt = tostring(heiko.values.opt(input.prompt) or "")
	local answer = tostring(heiko.values.opt(input.answer) or "")
	local run_id = tostring(heiko.values.opt(input.run_id) or "")
	local run_title = tostring(heiko.values.opt(input.run_title) or "")
	local slug = tostring(heiko.values.opt(input.slug) or "untitled")
	if slug == "" then
		slug = "untitled"
	end
	local turns = math.floor(tonumber(input.turns) or 0)
	local changed = math.floor(tonumber(input.changed) or 0)
	local issue_id = heiko.values.opt(input.issue_id)
	local issue_title = heiko.values.opt(input.issue_title)
	local head
	if type(issue_id) == "string" and issue_id ~= "" then
		head = "heiko/" .. issue_id .. "-" .. slug
	else
		head = "heiko/" .. slug .. "-" .. heiko.text.tail(run_id, 6)
	end
	local title_source = prompt
	if type(issue_title) == "string" and heiko.text.trim(issue_title) ~= "" then
		title_source = issue_title
	end
	local target_repo = heiko.text.trim(tostring(heiko.values.opt(input.repo) or ""))
	local extras = {}
	if type(input.closes) == "table" then
		local seen_closes = {}
		for _, ref in ipairs(input.closes) do
			if type(ref) == "string" then
				local trimmed = heiko.text.trim(ref)
				if trimmed ~= "" and not seen_closes[trimmed] then
					seen_closes[trimmed] = true
					table.insert(extras, "Closes " .. trimmed)
				end
			end
		end
	end
	if type(input.sibling_repos) == "table" and #input.sibling_repos > 0 then
		local siblings, seen_siblings = {}, {}
		for _, repo_name in ipairs(input.sibling_repos) do
			if type(repo_name) == "string" then
				local trimmed = heiko.text.trim(repo_name)
				if trimmed ~= "" and trimmed ~= target_repo and not seen_siblings[trimmed] then
					seen_siblings[trimmed] = true
					table.insert(siblings, trimmed)
				end
			end
		end
		if #siblings > 0 then
			table.insert(extras, "Paired repositories in this change set: `" .. table.concat(siblings, "`, `") .. "`.")
		end
	end
	local footer = "Made with heiko from run `" .. run_id .. "`"
	if type(issue_id) == "string" and issue_id ~= "" then
		footer = footer .. " (issue `" .. issue_id .. "`)"
	end
	footer = footer .. "."
	local body = answer
	if #extras > 0 then
		body = body .. "\n\n" .. table.concat(extras, "\n")
	end
	body = body .. "\n\n---\n" .. footer
	return {
		head = head,
		title = M.pr_title(title_source),
		body = body,
		-- What the run did, as the pull request's end card says it under
		-- its branch (the board `tool-states` of ADR 0075).
		summary = heiko.count.plural(changed, "file") .. " over " .. heiko.count.plural(turns, "turn"),
		tests = M.tests_passed(answer),
		draft = false,
		keep_pushing = true,
	}
end

return M
