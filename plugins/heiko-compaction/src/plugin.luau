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

-- Replaces older messages with the checkpoint `pending.summary` the
-- model wrote during the turn, keeping the active turn and at least
-- `pending.keep_recent_tokens` of newest messages intact.
local function checkpoint(view, pending, model, env)
	local summarized = compaction.summarized(view.messages, model.compacted)
	local cut = compaction.find_cut_point(view.messages, pending.keep_recent_tokens or 0)
	if cut.first_kept <= 1 then
		return nil
	end
	local files = compaction.files(summarized == 1 and model.compacted or nil)
	if cut.first_kept - 1 >= summarized + 1 then
		compaction.extract(files, compaction.slice(view.messages, { summarized + 1, cut.first_kept - 1 }))
	end
	return rewrite(
		view,
		{ kept_from = cut.first_kept },
		pending.summary,
		files,
		model,
		env,
		"Checkpointed the conversation so far"
	)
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
			description = "Estimated context size, model window, fill percentage, and message count as of the last completed turn.",
			parameters = {
				type = "object",
				properties = {},
				additionalProperties = false,
			},
			call = function(_, model)
				local last = model.last_status
					or { turn = 0, context_tokens = model.prefix_tokens or 0, messages = 1 }
				local out = {
					turn = last.turn,
					context_tokens = last.context_tokens,
					messages = last.messages,
					compacted = model.compacted ~= nil,
				}
				if last.window_tokens ~= nil and last.window_tokens > 0 then
					out.window_tokens = last.window_tokens
					out.fill_percent = math.floor(last.context_tokens * 100 / last.window_tokens + 0.5)
				end
				return out
			end,
		},
		context_compact = {
			kind = "change",
			description = "Checkpoints older messages in the working context into `summary` at the end of this turn, keeping the active turn (and optional `keep_recent_tokens`) intact while preserving the full run history on disk. Use after finishing a large investigation, log/test run, or image-heavy subtask to free working context.",
			parameters = {
				type = "object",
				properties = {
					summary = {
						type = "string",
						description = "Concise checkpoint of the user's goal, constraints, completed work, key findings and file paths, and next steps.",
					},
					keep_recent_tokens = {
						type = "integer",
						minimum = 0,
						description = "Approximate tokens of newest messages to keep verbatim after the checkpoint (default 0: keep only the active turn).",
					},
				},
				required = { "summary" },
				additionalProperties = false,
			},
			subject = "summary",
			call = function(args, model)
				local summary = heiko.text.trim(tostring(args.summary or ""))
				if summary == "" then
					error("summary must not be empty", 0)
				end
				local keep = heiko.values.opt(args.keep_recent_tokens) or 0
				if type(keep) ~= "number" or keep < 0 or math.floor(keep) ~= keep then
					error("keep_recent_tokens must be a non-negative integer", 0)
				end
				model.pending_checkpoint = {
					summary = summary,
					keep_recent_tokens = keep,
				}
				return { scheduled = true, keep_recent_tokens = keep }
			end,
		},
	},
	rewrite_context = function(view, model, env)
		local settings = env.settings
		local window = view.window
		if settings.window ~= nil and settings.window > 0 then
			window = settings.window
		end
		model.last_status = {
			turn = view.turn,
			context_tokens = view.tokens,
			window_tokens = window,
			messages = #view.messages,
		}
		if view.trigger == "turn_end" and model.pending_checkpoint ~= nil then
			local pending = model.pending_checkpoint
			model.pending_checkpoint = nil
			local rewritten = checkpoint(view, pending, model, env)
			if rewritten ~= nil then
				model.failures = 0
				model.retry_at = nil
				return rewritten
			end
		end
		if view.trigger == "overflow" then
			local rewritten, why = compact(view, model, env)
			if why ~= nil then
				error(why, 0)
			end
			model.failures = 0
			model.retry_at = nil
			return rewritten
		end
		-- Whoever offers an idle run judged it worth compacting.
		if view.trigger == "idle" then
			if not settings.idle then
				return nil
			end
			local rewritten, why = compact_in_context(view, model, env)
			if why ~= nil then
				error(why, 0)
			end
			model.failures = 0
			model.retry_at = nil
			return rewritten
		end
		local due = view.turn >= (model.retry_at or 0)
			and window ~= nil
			and compaction.should_compact(view.tokens, window, settings.reserve_tokens)
		if not due then
			return nil
		end
		local rewritten, why = compact(view, model, env)
		-- A failing summary is not paid for every turn, and a run with no
		-- turn cap is not left uncompacted for good.
		-- The model as it is now, after the summary came back.
		if why ~= nil then
			model.failures = (model.failures or 0) + 1
			model.retry_at = compaction.retry_at(view.turn, model.failures)
			heiko.log(why)
			return nil
		end
		model.failures = 0
		model.retry_at = nil
		return rewritten
	end,
	view = function(model, env)
		return { status = ui.status_line("watching the window") }
	end,
})
