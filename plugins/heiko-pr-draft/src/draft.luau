-- Pull request draft composition policy (ADR 0023, ADR 0070): branch name,
-- title normalization, test-count extraction, summary, and body template.
local heiko = require("heiko")

local M = {}

local MAX_TITLE_CHARS = 72

local function trim_end(text: string): string
	return (string.gsub(text, "[ \t\n\r\v\f]+$", ""))
end

local function first_line(text: string): string
	local nl = string.find(text, "\n", 1, true)
	local line = if nl then string.sub(text, 1, nl - 1) else text
	return (string.gsub(line, "\r$", ""))
end

-- A pull request's title from the run's prompt: its first line, up to 72
-- characters total (71 + `…` when cut), no trailing periods, and an upper-case
-- ASCII first letter (default `"Changes from heiko"` when empty).
function M.pr_title(prompt: string): string
	local line = heiko.text.trim(first_line(prompt))
	local _, truncated = heiko.text.prefix(line, MAX_TITLE_CHARS)
	local title = line
	if truncated then
		local head = heiko.text.prefix(line, MAX_TITLE_CHARS - 1)
		title = trim_end(head) .. "…"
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

-- `"14 tests passed"`, from an answer that says how many passed.
function M.tests_passed(answer: string): string?
	local words = {}
	for word in string.gmatch(answer, "%S+") do
		table.insert(words, word)
	end
	for i = 1, #words - 1 do
		local digits = (string.gsub(words[i], "^[^0-9]+", ""))
		digits = (string.gsub(digits, "[^0-9]+$", ""))
		if digits ~= "" and string.match(digits, "^[0-9]+$") then
			local count = tonumber(digits)
			if count and count <= 4294967295 and string.sub(words[i + 1], 1, 6) == "passed" then
				return tostring(math.floor(count)) .. " tests passed"
			end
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
	local head = "heiko/" .. slug .. "-" .. heiko.text.tail(run_id, 6)
	return {
		head = head,
		title = M.pr_title(prompt),
		body = answer .. "\n\n---\nMade with heiko from run `" .. run_id .. "`.",
		summary = run_title
			.. " changed "
			.. heiko.count.plural(changed, "file")
			.. " over "
			.. heiko.count.plural(turns, "turn")
			.. ".",
		tests = M.tests_passed(answer),
		draft = true,
		keep_pushing = true,
	}
end

return M
