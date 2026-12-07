-- Summarizing compaction (docs/reference/compaction.md, ADR 0050): when
-- a run's context nears its window, the older messages are summarized
-- in a request of their own and replaced by the summary, the newest kept
-- as they are. A context overflow summarizes at once, and an idle chat's
-- summary is asked in its own conversation, which the provider's cache
-- still holds. A failed summary past the threshold waits 2, 4, 8 and up
-- to 32 turns before it is tried again; on an overflow it fails the run.
local heiko = require("heiko")
local ui = heiko.ui
local compaction = require("compaction")

-- One summary request of its own, with pi's instructions, on the run's
-- model at the effort the run started at: the summary, or why it is
-- none.
local function summarize(request, model)
	local answer = heiko.infer({
		task = request,
		instructions = compaction.SYSTEM_PROMPT,
		effort = model.effort,
	})
	return compaction.summary_of(answer)
end

local function strip_file_tags(text)
	text = string.gsub(text, "\n*<read%-files>\n.-\n</read%-files>", "")
	text = string.gsub(text, "\n*<modified%-files>\n.-\n</modified%-files>", "")
	return heiko.text.trim(text)
end

-- Compaction's expandable Spine card body: the summary as markdown,
-- followed by any modified or read file lists.
local function card_body(summary, read_files, modified_files)
	local pieces = { ui.markdown(strip_file_tags(summary)) }
	if #modified_files > 0 then
		local paths = {}
		for _, path in ipairs(modified_files) do
			table.insert(paths, ui.mono(path))
		end
		table.insert(pieces, ui.heading("Modified"))
		table.insert(pieces, ui.row(paths))
	end
	if #read_files > 0 then
		local paths = {}
		for _, path in ipairs(read_files) do
			table.insert(paths, ui.mono(path))
		end
		table.insert(pieces, ui.heading("Read"))
		table.insert(pieces, ui.row(paths))
	end
	return ui.stack(pieces)
end

-- The rewrite to `summary` of what `plan` drops: the summary first, its
-- file lists after it, then the messages kept. It becomes the run's
-- latest compaction.
local function rewrite(view, plan, summary, files, model, env, says)
	local read_files, modified_files = compaction.file_lists(files)
	local body = card_body(summary, read_files, modified_files)
	summary ..= compaction.format_files(read_files, modified_files)
	local record = {
		summary = summary,
		tokens_before = view.tokens,
		read_files = array(read_files),
		modified_files = array(modified_files),
		timestamp = heiko.now(env) * 1000,
	}
	model.compacted = record
	local keep = {}
	for at = plan.kept_from, #view.messages do
		table.insert(keep, at)
	end
	return heiko.rewrite({
		keep = keep,
		insert = { { before = plan.kept_from, text = compaction.message(summary) } },
		drops_conversation = true,
		details = record,
		says = says or "Summarized the conversation so far",
		body = body,
	})
end

-- Minimum estimated size (or any attached image) for a tool result to
-- appear in `context_status().largest_results`.
local LARGEST_MIN_TOKENS = 100
local MAX_LARGEST_RESULTS = 8

-- Top heavy tool results remaining in context after optional `rewritten`.
local function largest_results(messages, rewritten)
	local opt = heiko.values.opt
	local rw = rewritten and opt(rewritten.rewrite) or nil
	local kept, dropped, replaced
	if rw ~= nil then
		kept, dropped, replaced = {}, {}, {}
		for _, idx in ipairs(opt(rw.keep) or {}) do
			kept[idx] = true
		end
		for _, id in ipairs(opt(rw.drop_calls) or {}) do
			dropped[id] = true
		end
		for _, item in ipairs(opt(rw.texts) or {}) do
			replaced[item.index] = item.text
		end
	end
	local candidates = {}
	for idx, msg in ipairs(messages) do
		local call = opt(msg.call)
		if msg.role == "toolResult" and call ~= nil and (kept == nil or kept[idx]) and (dropped == nil or not dropped[call]) then
			local tokens = opt(msg.tokens) or 0
			local images = opt(msg.images) or 0
			if replaced ~= nil and replaced[idx] ~= nil then
				tokens = math.max(1, math.ceil(#replaced[idx] / 4))
				images = 0
			end
			if tokens >= LARGEST_MIN_TOKENS or images > 0 then
				local entry = {
					index = idx,
					call_id = call,
					tool = opt(msg.name) or "tool",
					tokens = tokens,
				}
				if images > 0 then
					entry.images = images
				end
				table.insert(candidates, entry)
			end
		end
	end
	table.sort(candidates, function(a, b)
		if a.tokens ~= b.tokens then
			return a.tokens > b.tokens
		end
		return a.index < b.index
	end)
	local out = {}
	for i = 1, math.min(#candidates, MAX_LARGEST_RESULTS) do
		local entry = candidates[i]
		entry.index = nil
		table.insert(out, entry)
	end
	return out
end

-- Collects matching `drop_calls` and `texts` replacements across `messages`
-- in `[from_idx, #messages - 1]` (never touching the final message or the
-- call it answers). Accepts either the full `call_id` (`call_x|fc_y`) or its
-- `call_x` prefix before `|`.
local function short_call_id(id)
	local bar = string.find(id, "|", 1, true)
	if bar ~= nil then
		return string.sub(id, 1, bar - 1)
	end
	return nil
end

local function collect_prunes(messages, pending, from_idx)
	local opt = heiko.values.opt
	local count = #messages
	if count <= 1 then
		return {}, {}, {}
	end
	local protected = {}
	local function protect(id)
		protected[id] = true
		local short = short_call_id(id)
		if short ~= nil then
			protected[short] = true
		end
	end
	local last = messages[count]
	local last_call = opt(last.call)
	if last.role == "toolResult" and last_call ~= nil then
		protect(last_call)
	elseif last.role == "assistant" then
		for _, call in ipairs(opt(last.calls) or {}) do
			protect(call.id)
		end
	end

	local drop_wanted = {}
	for _, id in ipairs(opt(pending.drop_calls) or {}) do
		if not protected[id] then
			drop_wanted[id] = true
		end
	end
	local replace_map = opt(pending.replace_calls) or {}

	local function wants_drop(id)
		if protected[id] then
			return false
		end
		if drop_wanted[id] then
			return true
		end
		local short = short_call_id(id)
		return short ~= nil and not protected[short] and drop_wanted[short] == true
	end

	local function replacement_for(id)
		if protected[id] then
			return nil
		end
		local direct = opt(replace_map[id])
		if direct ~= nil then
			return direct
		end
		local short = short_call_id(id)
		if short ~= nil and not protected[short] then
			return opt(replace_map[short])
		end
		return nil
	end

	local drop_list, drop_seen, texts, lines = {}, {}, {}, {}
	for idx = math.max(1, from_idx), count - 1 do
		local msg = messages[idx]
		if msg.role == "assistant" then
			for _, call in ipairs(opt(msg.calls) or {}) do
				if wants_drop(call.id) and not drop_seen[call.id] then
					drop_seen[call.id] = true
					table.insert(drop_list, call.id)
					table.insert(lines, "- `" .. call.id .. "` (`" .. tostring(opt(call.name) or "tool") .. "`): dropped")
				end
			end
		else
			local call = opt(msg.call)
			if msg.role == "toolResult" and call ~= nil and not wants_drop(call) then
				local summary = replacement_for(call)
				if summary ~= nil then
					local tool_name = tostring(opt(msg.name) or "tool")
					local replacement = "[pruned " .. tool_name .. " result]\n" .. summary
					if msg.text ~= replacement or (opt(msg.images) or 0) > 0 then
						table.insert(texts, { index = idx, text = replacement })
						table.insert(lines, "- `" .. call .. "` (`" .. tool_name .. "`): " .. summary)
					end
				end
			end
		end
	end
	return drop_list, texts, lines
end

-- Surgically prunes specific tool results/calls in place without dropping
-- the surrounding conversation prefix or invalidating `model.compacted`.
local function prune_calls(view, pending, env)
	local drop_list, texts, lines = collect_prunes(view.messages, pending, 1)
	local total = #drop_list + #texts
	if total == 0 then
		return nil
	end
	local keep = {}
	for at = 1, #view.messages do
		table.insert(keep, at)
	end
	local says = "Pruned " .. total .. (total == 1 and " tool result" or " tool results") .. " from working context"
	return heiko.rewrite({
		keep = keep,
		drop_calls = #drop_list > 0 and array(drop_list) or nil,
		texts = #texts > 0 and array(texts) or nil,
		drops_conversation = false,
		details = {
			dropped_calls = array(drop_list),
			replaced_calls = #texts,
			tokens_before = view.tokens,
			timestamp = heiko.now(env) * 1000,
		},
		says = says,
		body = ui.stack({ ui.markdown(table.concat(lines, "\n")) }),
	})
end

-- Replaces older messages with the checkpoint `pending.summary` the
-- model wrote during the turn, keeping the active turn and at least
-- `pending.keep_recent_tokens` of newest messages intact, and applying any
-- surgical `replace_calls` / `drop_calls` within the kept suffix.
local function checkpoint(view, pending, model, env)
	local summary_text = heiko.values.opt(pending.summary)
	if summary_text == nil then
		return prune_calls(view, pending, env)
	end
	local summarized = compaction.summarized(view.messages, heiko.values.opt(model.compacted))
	local cut = compaction.find_cut_point(view.messages, heiko.values.opt(pending.keep_recent_tokens) or 0)
	if cut.first_kept <= 1 then
		return prune_calls(view, pending, env)
	end
	local files = compaction.files(summarized == 1 and heiko.values.opt(model.compacted) or nil)
	if cut.first_kept - 1 >= summarized + 1 then
		compaction.extract(files, compaction.slice(view.messages, { summarized + 1, cut.first_kept - 1 }))
	end
	local rewritten = rewrite(
		view,
		{ kept_from = cut.first_kept },
		summary_text,
		files,
		model,
		env,
		"Checkpointed the conversation so far"
	)
	local drop_list, texts = collect_prunes(view.messages, pending, cut.first_kept)
	if #drop_list > 0 then
		rewritten.rewrite.drop_calls = array(drop_list)
	end
	if #texts > 0 then
		rewritten.rewrite.texts = array(texts)
	end
	return rewritten
end

-- What the transcript opens with of the latest compaction: how many
-- messages are its summary, the plan of what to summarize past them, and
-- the files the summary carries.
local function planned(view, model, env)
	local record = model.compacted
	local summarized = compaction.summarized(view.messages, record)
	local plan = compaction.plan(view.messages, summarized, env.settings.keep_recent_tokens)
	local files = compaction.files(summarized == 1 and record or nil)
	return summarized, plan, files
end

-- Replaces the older messages with a summary: the history's, and a split
-- turn's start's, merged. Nothing when the cut keeps everything; nil and
-- why when a summary failed.
local function compact(view, model, env)
	local summarized, plan, files = planned(view, model, env)
	if plan == nil then
		return nil
	end
	local previous = summarized == 1 and model.compacted.summary or nil
	local history = compaction.slice(view.messages, plan.history)
	compaction.extract(files, history)
	local summary = previous or "No prior history."
	if #history > 0 then
		local why
		summary, why = summarize(compaction.summary_request(history, previous), model)
		if summary == nil then
			return nil, why
		end
	end
	if plan.turn_prefix ~= nil then
		local prefix = compaction.slice(view.messages, plan.turn_prefix)
		compaction.extract(files, prefix)
		local text, why = summarize(compaction.turn_prefix_request(prefix), model)
		if text == nil then
			return nil, why
		end
		summary = compaction.merge(summary, text)
	end
	return rewrite(view, plan, summary, files, model, env)
end

-- `compact`, the summary asked in the run's own conversation: the
-- messages it drops go as they are, then the prompt. One request covers
-- what a split turn would ask twice.
local function compact_in_context(view, model, env)
	local summarized, plan, files = planned(view, model, env)
	if plan == nil then
		return nil
	end
	compaction.extract(files, compaction.slice(view.messages, { summarized + 1, plan.kept_from - 1 }))
	local answer = heiko.infer({
		task = compaction.in_context_request(summarized == 1),
		conversation = plan.kept_from - 1,
	})
	local summary, why = compaction.summary_of(answer)
	if summary == nil then
		return nil, why
	end
	return rewrite(
		view,
		plan,
		summary,
		files,
		model,
		env,
		"Compacted while idle, before the prompt cache expired"
	)
end

return heiko.plugin({
	uses = { infer = true },
	settings = {
		schema = {
			type = "object",
			properties = {
				idle = { type = "boolean" },
				reserve_tokens = { type = "integer" },
				keep_recent_tokens = { type = "integer" },
				window = { type = "integer" },
			},
		},
		-- `window` 0 is the model's.
		default = {
			idle = true,
			reserve_tokens = compaction.RESERVE_TOKENS,
			keep_recent_tokens = compaction.KEEP_RECENT_TOKENS,
			window = 0,
		},
		view = function(settings, model, env)
			return ui.stack({ ui.toggle("idle", "Compact idle chats") })
		end,
	},
	-- The effort the run starts at, which its summaries ask at.
	start = function(input, model, env)
		model.effort = heiko.values.opt(input.effort)
		model.prefix_tokens = input.prefix_tokens or 0
	end,
	tools = {
		context_status = {
			kind = "look",
			description = "Estimated context size, model window, fill percentage, message count, and largest prunable tool results (`largest_results`) as of the last completed turn.",
			parameters = {
				type = "object",
				properties = {},
				additionalProperties = false,
			},
			call = function(_, model)
				local opt = heiko.values.opt
				local last = opt(model.last_status)
					or { turn = 0, context_tokens = opt(model.prefix_tokens) or 0, messages = 1 }
				local out = {
					turn = last.turn,
					context_tokens = last.context_tokens,
					messages = last.messages,
					compacted = opt(model.compacted) ~= nil,
				}
				local win = opt(last.window_tokens)
				if win ~= nil and win > 0 then
					out.window_tokens = win
					out.fill_percent = math.floor(last.context_tokens * 100 / win + 0.5)
				end
				local largest = opt(last.largest_results)
				if largest ~= nil and #largest > 0 then
					out.largest_results = largest
				end
				return out
			end,
		},
		context_compact = {
			kind = "change",
			description = "Prunes specific bloated tool results/images (`replace_calls`, `drop_calls`) or checkpoints older messages into `summary` at the end of this turn while preserving the full run history on disk. Prefer `replace_calls` / `drop_calls` (using `call_id`s from `context_status`) to condense large logs or screenshots in place without losing the surrounding conversation; pass `summary` for a full subtask checkpoint.",
			parameters = {
				type = "object",
				properties = {
					summary = {
						type = "string",
						description = "Optional checkpoint of the user's goal, constraints, completed work, key findings and file paths, and next steps. Omit when only pruning specific calls.",
					},
					keep_recent_tokens = {
						type = "integer",
						minimum = 0,
						description = "Approximate tokens of newest messages to keep verbatim after `summary` (default 0: keep only the active turn).",
					},
					replace_calls = {
						type = "object",
						additionalProperties = { type = "string" },
						description = "Map of `{ [call_id] = concise_summary }` replacing bloated tool results or already-inspected images in place while keeping the surrounding conversation intact.",
					},
					drop_calls = {
						type = "array",
						items = { type = "string" },
						description = "Tool `call_id`s whose call and result should be removed outright (e.g., dead-end probes or noisy retries).",
					},
				},
				additionalProperties = false,
			},
			subject = "summary",
			call = function(args, model)
				local raw_summary = heiko.values.opt(args.summary)
				local summary = nil
				if raw_summary ~= nil then
					summary = heiko.text.trim(tostring(raw_summary))
					if summary == "" then
						error("summary must not be empty", 0)
					end
				end
				local raw_keep = heiko.values.opt(args.keep_recent_tokens)
				local keep = raw_keep or 0
				if type(keep) ~= "number" or keep < 0 or math.floor(keep) ~= keep then
					error("keep_recent_tokens must be a non-negative integer", 0)
				end

				local raw_replace = heiko.values.opt(args.replace_calls)
				local replace_calls = {}
				local replace_count = 0
				if raw_replace ~= nil then
					if type(raw_replace) ~= "table" then
						error("replace_calls must be a map of call_id to summary string", 0)
					end
					for call_id, text in pairs(raw_replace) do
						local id = heiko.text.trim(tostring(call_id))
						local body = heiko.text.trim(tostring(text))
						if id == "" or body == "" then
							error("replace_calls entries must have non-empty call_id and summary", 0)
						end
						replace_calls[id] = body
						replace_count += 1
					end
				end

				local raw_drop = heiko.values.opt(args.drop_calls)
				local drop_calls = {}
				if raw_drop ~= nil then
					if type(raw_drop) ~= "table" then
						error("drop_calls must be an array of call_id strings", 0)
					end
					for _, call_id in ipairs(raw_drop) do
						local id = heiko.text.trim(tostring(call_id))
						if id == "" then
							error("drop_calls entries must be non-empty call_id strings", 0)
						end
						table.insert(drop_calls, id)
					end
				end

				if summary == nil and replace_count == 0 and #drop_calls == 0 then
					error("context_compact requires summary, replace_calls, or drop_calls", 0)
				end

				local pending = heiko.values.opt(model.pending_checkpoint) or {
					replace_calls = {},
					drop_calls = {},
				}
				pending.replace_calls = heiko.values.opt(pending.replace_calls) or {}
				pending.drop_calls = heiko.values.opt(pending.drop_calls) or {}
				if summary ~= nil then
					pending.summary = summary
					pending.keep_recent_tokens = keep
				elseif raw_keep ~= nil and heiko.values.opt(pending.summary) ~= nil then
					pending.keep_recent_tokens = keep
				end
				for id, body in pairs(replace_calls) do
					pending.replace_calls[id] = body
				end
				local seen_drop = {}
				for _, id in ipairs(pending.drop_calls) do
					seen_drop[id] = true
				end
				for _, id in ipairs(drop_calls) do
					if not seen_drop[id] then
						seen_drop[id] = true
						table.insert(pending.drop_calls, id)
					end
				end
				pending.drop_calls = array(pending.drop_calls)
				model.pending_checkpoint = pending

				local out = { scheduled = true }
				if heiko.values.opt(pending.summary) ~= nil then
					out.keep_recent_tokens = heiko.values.opt(pending.keep_recent_tokens) or 0
				end
				if replace_count > 0 then
					out.replace_calls = replace_count
				end
				if #drop_calls > 0 then
					out.drop_calls = #drop_calls
				end
				return out
			end,
		},
	},
	rewrite_context = function(view, model, env)
		local opt = heiko.values.opt
		local settings = env.settings
		local window = opt(view.window)
		if opt(settings.window) ~= nil and settings.window > 0 then
			window = settings.window
		end
		local function record_status(rewritten)
			local largest = largest_results(view.messages, rewritten)
			model.last_status = {
				turn = view.turn,
				context_tokens = view.tokens,
				window_tokens = window,
				messages = #view.messages,
				largest_results = #largest > 0 and array(largest) or nil,
			}
			return rewritten
		end
		if view.trigger == "turn_end" and opt(model.pending_checkpoint) ~= nil then
			local pending = opt(model.pending_checkpoint)
			model.pending_checkpoint = nil
			local rewritten = checkpoint(view, pending, model, env)
			if rewritten ~= nil then
				model.failures = 0
				model.retry_at = nil
				return record_status(rewritten)
			end
		end
		if view.trigger == "overflow" then
			local rewritten, why = compact(view, model, env)
			if why ~= nil then
				record_status(nil)
				error(why, 0)
			end
			model.failures = 0
			model.retry_at = nil
			return record_status(rewritten)
		end
		-- Whoever offers an idle run judged it worth compacting.
		if view.trigger == "idle" then
			if not settings.idle then
				return record_status(nil)
			end
			local rewritten, why = compact_in_context(view, model, env)
			if why ~= nil then
				record_status(nil)
				error(why, 0)
			end
			model.failures = 0
			model.retry_at = nil
			return record_status(rewritten)
		end
		local due = view.turn >= (model.retry_at or 0)
			and window ~= nil
			and compaction.should_compact(view.tokens, window, settings.reserve_tokens)
		if not due then
			return record_status(nil)
		end
		local rewritten, why = compact(view, model, env)
		-- A failing summary is not paid for every turn, and a run with no
		-- turn cap is not left uncompacted for good.
		-- The model as it is now, after the summary came back.
		if why ~= nil then
			model.failures = (model.failures or 0) + 1
			model.retry_at = compaction.retry_at(view.turn, model.failures)
			heiko.log(why)
			return record_status(nil)
		end
		model.failures = 0
		model.retry_at = nil
		return record_status(rewritten)
	end,
	view = function(model, env)
		return { status = ui.status_line("watching the window") }
	end,
})
