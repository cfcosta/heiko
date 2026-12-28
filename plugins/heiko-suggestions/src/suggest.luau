--!strict
-- What a suggestion is asked from, and what is kept of the answer (ADR
-- 0063): a run's conversation cut to what the model needs, the request
-- with its rules, and the workspace's list, which an answer replaces
-- the pending part of.
local heiko = require("@heiko")
local text = heiko.text

export type TranscriptCall = {
	id: string?,
	name: string,
}

export type TranscriptMessage = {
	role: string,
	text: string?,
	calls: { TranscriptCall }?,
	call: string?,
}

export type DigestCall = {
	id: string?,
	name: string,
	result: string?,
}

export type Digest = {
	asks: { string },
	answer: string?,
	calls: { DigestCall },
}

export type SuggestionStatus = "pending" | "taken" | "dismissed"

export type Suggestion = {
	id: string,
	title: string,
	prompt: string,
	why: string,
	run: string?,
	model: string,
	at: number,
	status: SuggestionStatus,
}

export type RawSuggestion = {
	title: string?,
	prompt: string?,
	why: string?,
}

export type ComposerHint = {
	placeholder: string,
	prompt: string,
}

local suggest = {}

-- How many suggestions a workspace keeps pending, by default and at most.
suggest.COUNT = 3
suggest.MAX_COUNT = 5

-- The longest title, in characters: the composer shows it on one line.
suggest.TITLE_CHARS = 60

-- How long a pending suggestion is shown, in seconds: a week.
suggest.SHOWN_FOR = 7 * 24 * 3600

-- What is kept of a conversation, in characters: each of the person's
-- last messages (the end, where their own words are, after what heiko
-- put before them), the last answer, and the start of each result.
suggest.ASKS = 4
suggest.ASK_CHARS = 600
suggest.ANSWER_CHARS = 1500
suggest.CALLS = 24
suggest.RESULT_CHARS = 160

-- The answer's schema, for `count` suggestions at most.
function suggest.schema(count: number): { [string]: any }
	return {
		type = "object",
		properties = {
			suggestions = {
				type = "array",
				maxItems = count,
				items = {
					type = "object",
					properties = {
						title = { type = "string", minLength = 1, maxLength = suggest.TITLE_CHARS },
						prompt = { type = "string", minLength = 1 },
						why = { type = "string", minLength = 1 },
					},
					required = { "title", "prompt", "why" },
					additionalProperties = false,
				},
			},
		},
		required = { "suggestions" },
		additionalProperties = false,
	}
end

-- `value` trimmed, its last `chars` characters when it is longer.
local function tail(value: string?, chars: number): string
	return text.clip(text.trim(value or ""), 0, chars)
end

-- `value` trimmed, its first `chars` characters when it is longer.
local function head(value: string?, chars: number): string
	local kept: string, more: boolean = text.prefix(text.trim(value or ""), chars)
	if more then
		return `{kept}…`
	end
	return kept
end

local function last<T>(list: { T }, count: number): { T }
	local out: { T } = {}
	for at = math.max(1, #list - count + 1), #list do
		table.insert(out, list[at])
	end
	return out
end

-- What a conversation (`heiko.cmd.transcript()`'s messages) comes to:
-- `{ asks, answer, calls }`, or nil when the person said nothing in it.
function suggest.digest(messages: { TranscriptMessage }?): Digest?
	local asks: { string } = {}
	local calls: { DigestCall } = {}
	local answer: string? = nil
	local results_by_id: { [string]: string } = {}
	local positional: { string } = {}
	local has_ids = false
	for _, message in messages or {} do
		if message.role == "user" then
			local said = tail(message.text, suggest.ASK_CHARS)
			if said ~= "" then
				table.insert(asks, said)
			end
		elseif message.role == "assistant" then
			if message.text ~= nil and text.trim(message.text) ~= "" then
				answer = message.text
			end
			for _, call in message.calls or {} do
				table.insert(calls, { id = call.id, name = call.name })
			end
		elseif message.role == "toolResult" then
			local snippet = head(message.text, suggest.RESULT_CHARS)
			if message.call ~= nil then
				has_ids = true
				results_by_id[message.call] = snippet
			end
			table.insert(positional, snippet)
		end
	end
	if #asks == 0 then
		return nil
	end
	-- Pair results by call id when transcripts carry them; fall back to
	-- positional order for transcripts without ids.
	for at, call in calls do
		if has_ids and call.id ~= nil then
			call.result = results_by_id[call.id]
		else
			call.result = positional[at]
		end
		call.id = nil
	end
	return {
		asks = last(asks, suggest.ASKS),
		answer = if answer ~= nil then head(answer, suggest.ANSWER_CHARS) else nil,
		calls = last(calls, suggest.CALLS),
	}
end

-- The request for `count` suggestions from `digest`, with the titles the
-- person already took or dismissed.
function suggest.request(digest: Digest, turned_down: { string }, count: number): string
	local out: { string } = {
		`Suggest at most {count} next runs for a coding agent in this owner, from the conversation of the run that just ended. `
			.. "Each is something the person would plausibly ask for next. "
			.. "Base each one only on what the conversation shows, and name that in `why`. "
			.. "Do not suggest deleting, publishing, pushing, deploying or spending anything, "
			.. "and do not suggest doing again what the run already did. "
			.. "`title` is an imperative line of at most "
			.. suggest.TITLE_CHARS
			.. " characters, without quotes or trailing punctuation. "
			.. "`prompt` is the full message the person would send, in their language. "
			.. "Fewer, or none, is better than a guess.",
	}
	if #turned_down > 0 then
		table.insert(out, "\n\nThe person already took or dismissed these; do not suggest them again:")
		for _, title in turned_down do
			table.insert(out, `\n- {title}`)
		end
	end
	table.insert(out, "\n\nWhat the person asked, oldest first:")
	for _, ask in digest.asks do
		table.insert(out, `\n<ask>\n{ask}\n</ask>`)
	end
	if #digest.calls > 0 then
		table.insert(out, "\n\nThe tools the run called, and the start of what each gave:")
		for _, call in digest.calls do
			local suffix = if call.result then `: {call.result}` else ""
			table.insert(out, `\n- {call.name}{suffix}`)
		end
	end
	if digest.answer ~= nil then
		table.insert(out, `\n\nIts last answer:\n<answer>\n{digest.answer}\n</answer>`)
	end
	return table.concat(out)
end

-- The titles the person took or dismissed, newest first.
function suggest.turned_down(list: { Suggestion }): { string }
	local out: { string } = {}
	for at = #list, 1, -1 do
		local s = list[at]
		if s.status == "taken" or s.status == "dismissed" then
			table.insert(out, s.title)
		end
	end
	return out
end

-- `title` on one line, without quotes or trailing punctuation, at most
-- TITLE_CHARS: nil when nothing is left.
local OPENING: { string } = { '"', "'", "`", "“", "‘" }
local CLOSING: { string } = { '"', "'", "`", "”", "’", ".", "!", "?", ":", ";", "," }

-- `s` without the strings of `list` it starts with (`at_end` false) or
-- ends with: whole characters, never a byte of one.
local function strip(s: string, list: { string }, at_end: boolean): string
	local cut = true
	while cut do
		cut = false
		for _, mark in list do
			if not at_end and string.sub(s, 1, #mark) == mark then
				s, cut = string.sub(s, #mark + 1), true
			elseif at_end and #s >= #mark and string.sub(s, -#mark) == mark then
				s, cut = string.sub(s, 1, #s - #mark), true
			end
		end
	end
	return s
end

function suggest.clean(title: string?): string?
	local cleaned: string = text.one_line(title or "")
	repeat
		local before = cleaned
		cleaned = text.trim(strip(strip(cleaned, OPENING, false), CLOSING, true))
	until cleaned == before
	if cleaned == "" then
		return nil
	end
	local kept: string = text.prefix(cleaned, suggest.TITLE_CHARS)
	return text.trim(kept)
end

-- `list` with its pending suggestions replaced by `answered`, made at
-- `at` from the run `run` by `model`: the taken and dismissed stay, at
-- most `keep` of them, oldest dropped first.
suggest.KEEP_TURNED_DOWN = 20

function suggest.merge(
	list: { Suggestion },
	answered: { RawSuggestion }?,
	run: string?,
	model: string,
	at: number,
	count: number
): ({ Suggestion }, number)
	local out: { Suggestion } = array({})
	local down = 0
	for at_ = #list, 1, -1 do
		local s = list[at_]
		if s.status ~= "pending" and down < suggest.KEEP_TURNED_DOWN then
			down += 1
			table.insert(out, 1, s)
		end
	end
	local seen: { [string]: boolean } = {}
	for _, s in out do
		seen[string.lower(s.title)] = true
	end
	local added = 0
	for n, given in answered or {} do
		local title = suggest.clean(given.title)
		local prompt: string = text.trim(given.prompt or "")
		if title ~= nil and prompt ~= "" and not seen[string.lower(title)] and added < count then
			seen[string.lower(title)] = true
			added += 1
			table.insert(out, {
				id = `{at}-{n}`,
				title = title,
				prompt = prompt,
				why = text.trim(given.why or ""),
				run = run,
				model = model,
				at = at,
				status = "pending" :: SuggestionStatus,
			})
		end
	end
	return out, added
end

-- The pending suggestions shown at `now`, newest first.
function suggest.pending(list: { Suggestion }, now: number): { Suggestion }
	local out: { Suggestion } = {}
	for at = #list, 1, -1 do
		local s = list[at]
		if s.status == "pending" and now - s.at < suggest.SHOWN_FOR then
			table.insert(out, s)
		end
	end
	return out
end

-- What the composer of a new run shows at `now`: the newest pending
-- suggestion, as `{ placeholder, prompt }`, or nil.
function suggest.hint(list: { Suggestion }, now: number): ComposerHint?
	local s = suggest.pending(list, now)[1]
	if s == nil then
		return nil
	end
	return { placeholder = s.title, prompt = s.prompt }
end

-- `list` with the pending suggestion whose prompt `input` is marked
-- `status`, and whether one was: by its prompt, as Tab wrote it, or by
-- its id.
function suggest.mark(list: { Suggestion }, match: string, status: SuggestionStatus): ({ Suggestion }, boolean)
	for _, s in list do
		if s.status == "pending" and (s.id == match or text.trim(s.prompt) == text.trim(match)) then
			s.status = status
			return list, true
		end
	end
	return list, false
end

-- The newest model of `wanted` (semantic tier like `"fast"` or family like
-- `"luna"`) the plan offers, from `env.models`, or `wanted` when none match.
function suggest.model_of(models: { any }?, wanted: string): string
	local found = heiko.find_model(models, wanted)
	return if found then found.id else wanted
end

return suggest
