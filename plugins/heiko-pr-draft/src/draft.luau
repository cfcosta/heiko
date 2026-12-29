-- Pull request draft composition policy (ADR 0023, ADR 0070) includes
-- title normalization, summary, and body template.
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

local function unique_strings(list)
	local out, seen = {}, {}
	if type(list) ~= "table" then
		return out
	end
	for _, value in ipairs(list) do
		if type(value) == "string" then
			local trimmed = heiko.text.trim(value)
			if trimmed ~= "" and not seen[trimmed] then
				seen[trimmed] = true
				table.insert(out, trimmed)
			end
		end
	end
	return out
end

-- Composes the full `heiko.pr-draft` output from the host's input table.
function M.compose(input: { [string]: any }): { [string]: any }
	local prompt = tostring(heiko.values.opt(input.prompt) or "")
	local answer = tostring(heiko.values.opt(input.answer) or "")
	local run_id = tostring(heiko.values.opt(input.run_id) or "")
	local turns = math.floor(tonumber(input.turns) or 0)
	local changed = math.floor(tonumber(input.changed) or 0)
	local issue_id = heiko.values.opt(input.issue_id)
	local issue_title = heiko.values.opt(input.issue_title)
	local title_source = prompt
	if type(issue_title) == "string" and heiko.text.trim(issue_title) ~= "" then
		title_source = issue_title
	end
	local extras = {}
	for _, ref in ipairs(unique_strings(input.closes)) do
		table.insert(extras, "Closes " .. ref)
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
		title = M.pr_title(title_source),
		body = body,
		-- What the run did, as the pull request's end card says it under
		-- its branch (the board `tool-states` of ADR 0075).
		summary = heiko.count.plural(changed, "file") .. " over " .. heiko.count.plural(turns, "turn"),
		draft = false,
		keep_pushing = true,
	}
end

return M
