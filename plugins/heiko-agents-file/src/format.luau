-- Formats a repository's AGENTS.md into the instructions section added when
-- a run starts (ADR 0020, ADR 0070).
local heiko = require("heiko")

local M = {}

M.FILE = "AGENTS.md"
M.LIMIT = 32 * 1024
M.HEADING = "# The repository's instructions"

-- Cuts `text` to at most `limit` bytes without splitting a UTF-8 character.
function M.cut_utf8(text: string, limit: number): (string, boolean)
	return heiko.text.cut_bytes(text, limit)
end

-- Trims trailing ASCII whitespace, matching Rust's `trim_end` on ASCII.
local function trim_end(text: string): string
	return (string.gsub(text, "[ \t\n\r\v\f]+$", ""))
end

-- Builds the instructions section for `text` read from `AGENTS.md`, cutting
-- at `limit` (default `M.LIMIT`) on a UTF-8 character boundary with a note
-- when longer. Returns `nil` when `text` is blank.
function M.section(text: string, limit: number?): string?
	local cap = limit or M.LIMIT
	local kept, cut = M.cut_utf8(text, cap)
	local body = trim_end(kept)
	if heiko.text.trim(body) == "" then
		return nil
	end
	local out = M.HEADING
		.. "\n\nThese are the instructions of the repository you work in, from "
		.. M.FILE
		.. " at its root. Follow them.\n\n"
		.. body
	if cut then
		out ..= "\n\n["
			.. M.FILE
			.. " was cut here: it is longer than "
			.. tostring(math.floor(cap / 1024))
			.. " KiB. Read the file for the rest.]"
	end
	return out
end

return M
