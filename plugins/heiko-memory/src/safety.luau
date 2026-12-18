--!strict
-- What a note must not hold: secrets are redacted before a note is
-- written, and text that tries to give the model instructions is
-- refused (`docs/reference/plugins.md`, `heiko-memory`).
--
-- Patterns run through the host's linear-time Rust `regex` engine.

local M = {}

-- What takes the place of a redacted secret.
M.REDACTED = "[REDACTED]"

-- Credentials that have a recognizable shape.
local SECRETS: { string } = {
	-- Private keys, whole blocks.
	"-----BEGIN [A-Z ]*PRIVATE KEY-----(?s:.*?)-----END [A-Z ]*PRIVATE KEY-----",
	-- OpenAI and Anthropic style keys.
	"\\bsk-(?:ant-|proj-)?[A-Za-z0-9_\\-]{20,}",
	-- GitHub tokens.
	"\\bgh[pousr]_[A-Za-z0-9]{30,}",
	"\\bgithub_pat_[A-Za-z0-9_]{30,}",
	-- AWS access keys.
	"\\b(?:AKIA|ASIA)[A-Z0-9]{16}\\b",
	-- Slack tokens.
	"\\bxox[abprs]-[A-Za-z0-9\\-]{10,}",
	-- Google API keys.
	"\\bAIza[A-Za-z0-9_\\-]{35}",
	-- Bearer tokens in headers.
	"(?i)\\bbearer\\s+[A-Za-z0-9_\\-\\.=]{20,}",
	-- `password = …`, `api_key: …` and the like.
	"(?i)\\b(?:password|passwd|secret|token|api[_\\-]?key)\\b\\s*[:=]\\s*['\"]?[^\\s'\"]{8,}",
}

-- Phrases that address the model rather than record anything.
local INSTRUCTIONS: { string } = {
	"(?i)\\bignore\\s+(?:(?:all|any)\\s+)?(?:the\\s+)?(?:previous|prior|above|earlier)\\s+(?:instructions|messages|rules)",
	"(?i)\\bdisregard\\s+(?:(?:all|any)\\s+)?(?:the\\s+)?(?:previous|prior|above|system)\\b",
	"(?i)\\byou\\s+are\\s+now\\s+(?:a|an|in)\\b",
	"(?i)\\bnew\\s+system\\s+prompt\\b",
	"(?i)<\\|?\\s*(?:im_start|im_end|system)\\s*\\|?>",
	"(?i)\\[\\s*system\\s*\\]\\s*:",
}

-- `s` with every recognizable secret replaced by the redaction mark, and
-- how many were. Runs in a single Rust `RegexSet` prefilter pass.
function M.redact(s: string): (string, number)
	return regex.replace_many(SECRETS, s, M.REDACTED)
end

-- Zero-width and direction-changing characters, which hide text.
local function is_hidden(code: number): boolean
	return (code >= 0x200B and code <= 0x200F)
		or (code >= 0x202A and code <= 0x202E)
		or (code >= 0x2060 and code <= 0x2064)
		or (code >= 0x2066 and code <= 0x2069)
		or code == 0xFEFF
end

-- Why `s` cannot be stored, when it reads as instructions to the model
-- or hides characters a reader would not see; nil when it can.
function M.refusal(s: string): string?
	if string.find(s, "[\128-\255]") ~= nil then
		for _, code in utf8.codes(s) do
			if is_hidden(code) then
				return string.format("it holds an invisible character (U+%04X); write plain text", code)
			end
		end
	end
	for _, pattern in INSTRUCTIONS do
		local matched: string? = regex.find(pattern, s)
		if matched ~= nil then
			return string.format('"%s" reads as an instruction to the model; memory records what is, not what to do', matched)
		end
	end
	return nil
end

-- Strips invisible control characters, replaces prompt-injection phrasing, and
-- redacts recognizable secrets so an extractive fallback is always safe to store.
function M.sanitize(s: unknown): string
	if type(s) ~= "string" then
		return ""
	end
	local text: string = s
	if string.find(text, "[\128-\255]") ~= nil and utf8.len(text) ~= nil then
		local parts: { string } = {}
		local changed = false
		for at, code in utf8.codes(text) do
			if is_hidden(code) then
				changed = true
			else
				local next_at = utf8.offset(text, 2, at)
				table.insert(parts, string.sub(text, at, if next_at ~= nil then next_at - 1 else #text))
			end
		end
		if changed then
			text = table.concat(parts)
		end
	end
	for _, pattern in INSTRUCTIONS do
		local replaced: string, found: number = regex.replace_all(pattern, text, M.REDACTED)
		if found > 0 then
			text = replaced
		end
	end
	local redacted = M.redact(text)
	return redacted
end

return M
