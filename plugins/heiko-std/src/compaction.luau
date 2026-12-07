-- `heiko.compaction`: pure transcript serialization, cut-point planning, and
-- context-window budget helpers shared across compaction and watcher plugins.

return function(heiko)
local compaction = {}
heiko.compaction = compaction

local DEFAULT_RESULT_CHARS = 2000
local DEFAULT_MAX_BACKOFF = 32

-- Effective context window: `settings.window` when positive, else `view.window`
-- when positive, else nil.
function compaction.window_of(view, settings)
	local opt = heiko.values.opt
	local configured = settings and opt(settings.window) or nil
	if type(configured) == "number" and configured > 0 then
		return configured
	end
	local from_view = view and opt(view.window) or nil
	if type(from_view) == "number" and from_view > 0 then
		return from_view
	end
	return nil
end

-- Whether `tokens` exceeds `max(window - reserve, 0)` (false when `window` is
-- nil or `json.null`).
function compaction.overfull(tokens, window, reserve)
	window = heiko.values.opt(window)
	if type(window) ~= "number" then
		return false
	end
	return tokens > math.max(window - (reserve or 0), 0)
end

-- Exponential turn backoff (`turn + min(2 ^ failures, max_backoff)`), capped at
-- `max_backoff` (default 32).
function compaction.backoff_turn(turn, failures, max_backoff)
	return turn + math.min(2 ^ failures, max_backoff or DEFAULT_MAX_BACKOFF)
end

-- Finds where to cut `messages` so at least `keep_tokens` of the newest stay
-- intact without splitting a tool result from its call: `{ first_kept, split,
-- turn_start? }`.
function compaction.cut_tail(messages, keep_tokens)
	local cuts = {}
	for at, message in ipairs(messages) do
		if message.role ~= "toolResult" then
			table.insert(cuts, at)
		end
	end
	if #cuts == 0 then
		return { first_kept = 1, split = false }
	end
	local added = 0
	local cut = cuts[1]
	for at = #messages, 1, -1 do
		local tokens = messages[at].tokens or 0
		if tokens ~= 0 then
			added += tokens
			if added >= keep_tokens then
				cut = cuts[#cuts]
				for _, candidate in ipairs(cuts) do
					if candidate >= at then
						cut = candidate
						break
					end
				end
				break
			end
		end
	end
	if messages[cut].role == "user" then
		return { first_kept = cut, split = false }
	end
	for at = cut, 1, -1 do
		if messages[at].role == "user" then
			return { first_kept = cut, turn_start = at, split = true }
		end
	end
	return { first_kept = cut, split = false }
end

local function ordered_args(call)
	local args = call.args
	if type(args) ~= "table" then
		local ok, decoded = pcall(json.decode, call.json or "{}")
		args = ok and type(decoded) == "table" and decoded or {}
	end
	local keys = call.order
	if type(keys) ~= "table" or #keys == 0 then
		keys = heiko.values.sorted_keys(args)
	end
	return args, keys
end

-- Formats `call`'s arguments as `key=value, ...` in compact JSON, preserving
-- `call.order` when given and falling back to sorted keys.
function compaction.format_call_args(call)
	local args, keys = ordered_args(call)
	local written = {}
	for _, key in ipairs(keys) do
		if args[key] ~= nil then
			table.insert(written, key .. "=" .. json.encode(args[key]))
		end
	end
	return table.concat(written, ", ")
end

-- Formats `call`'s arguments as a compact JSON object `{"k":v,...}` in
-- `call.order` when given (falling back to sorted keys).
function compaction.format_call_json(call)
	local args, keys = ordered_args(call)
	local parts = {}
	for _, key in ipairs(keys) do
		if args[key] ~= nil then
			table.insert(parts, json.encode(key) .. ":" .. json.encode(args[key]))
		end
	end
	return "{" .. table.concat(parts, ",") .. "}"
end

local function truncate_result(text, most, format_more)
	local total = utf8.len(text) or #text
	if total <= most then
		return text
	end
	local more = total - most
	local suffix = format_more and format_more(more) or ("\n\n[... " .. more .. " more characters truncated]")
	local cut = utf8.offset(text, most + 1)
	if cut == nil then
		return string.sub(text, 1, most) .. suffix
	end
	return string.sub(text, 1, cut - 1) .. suffix
end

-- Serializes `messages` into flat conversation text separated by blank lines.
-- `opts` may customize `user_label` (`"[User]: "`), `assistant_label`
-- (`"[Assistant]: "`), `thinking` (boolean, default true), `thinking_label`
-- (`"[Assistant thinking]: "`), `calls_label` (`"[Assistant tool calls]: "`),
-- `per_call_label` (emits one block per call instead of grouping with `; `),
-- `result_label` (`"[Tool result]: "`), `result_chars` (default 2000), and
-- `truncated` (`function(more) -> suffix`).
function compaction.transcript(messages, opts)
	opts = opts or {}
	local user_label = opts.user_label or "[User]: "
	local assistant_label = opts.assistant_label or "[Assistant]: "
	local include_thinking = opts.thinking ~= false
	local thinking_label = opts.thinking_label or "[Assistant thinking]: "
	local calls_label = opts.calls_label or "[Assistant tool calls]: "
	local per_call_label = opts.per_call_label
	local result_label = opts.result_label or "[Tool result]: "
	local result_chars = opts.result_chars or DEFAULT_RESULT_CHARS
	local format_more = opts.truncated

	local parts = {}
	for _, message in ipairs(messages or {}) do
		local text = message.text or ""
		if message.role == "user" then
			if text ~= "" then
				table.insert(parts, user_label .. text)
			end
		elseif message.role == "assistant" then
			if include_thinking and message.thinking ~= nil then
				table.insert(parts, thinking_label .. message.thinking)
			end
			if text ~= "" then
				table.insert(parts, assistant_label .. text)
			end
			if per_call_label ~= nil then
				for _, call in ipairs(message.calls or {}) do
					table.insert(parts, per_call_label .. call.name .. "(" .. compaction.format_call_args(call) .. ")")
				end
			else
				local calls = {}
				for _, call in ipairs(message.calls or {}) do
					table.insert(calls, call.name .. "(" .. compaction.format_call_args(call) .. ")")
				end
				if #calls > 0 then
					table.insert(parts, calls_label .. table.concat(calls, "; "))
				end
			end
		elseif text ~= "" then
			table.insert(parts, result_label .. truncate_result(text, result_chars, format_more))
		end
	end
	return table.concat(parts, "\n\n")
end

end
