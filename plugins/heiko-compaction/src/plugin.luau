--!strict
-- Two-stage compaction (docs/reference/compaction.md, ADR 0050): when
-- a run's context nears its window, Pass 1 deterministically elides
-- stale large tool outputs and deduplicates repeated reads outside the
-- recent tail without calling the model; if that brings estimated tokens
-- below threshold, summarization is skipped. Otherwise (or on overflow),
-- Pass 2 summarizes the older messages in a request of their own and
-- replaces them with the summary, keeping the newest as they are. An
-- idle chat's summary is asked in its own conversation, which the
-- provider's cache still holds. A failed summary past the threshold
-- waits 2, 4, 8 and up to 32 turns before it is tried again; on an
-- overflow it fails the run.
local heiko = require("@heiko")
local ui: any = heiko.ui
local compaction = require("./compaction")

type CompactionSettings = {
	idle: boolean?,
	reserve_tokens: number?,
	keep_recent_tokens: number?,
	window: number?,
	elide_enabled: boolean?,
	elide_tool_output_chars: number?,
}

type CompactionModel = {
	effort: string?,
	compacted: any?,
	failures: number?,
	retry_at: number?,
}

type CompactionEnv = {
	settings: CompactionSettings,
	now: any,
}

type ContextView = {
	messages: { any },
	tokens: number,
	turn: number,
	trigger: string?,
	window: number?,
}

type StartInput = {
	effort: string?,
}

type ElidedSummary = {
	texts: { any },
	elided_count: number,
	deduplicated_count: number,
	tokens_saved: number,
	chars_saved: number,
}

-- One summary request of its own, with pi's instructions, on the run's
-- model at the effort the run started at: the summary, or why it is
-- none.
local function summarize(request: string, model: CompactionModel): (string?, string?)
	local answer = heiko.infer({
		task = request,
		instructions = compaction.SYSTEM_PROMPT,
		effort = model.effort,
	})
	return compaction.summary_of(answer)
end

local function strip_file_tags(text: string): string
	text = string.gsub(text, "\n*<read%-files>\n.-\n</read%-files>", "")
	text = string.gsub(text, "\n*<modified%-files>\n.-\n</modified%-files>", "")
	return heiko.text.trim(text)
end

local function file_row(title: string, files: { string }): { any }?
	if #files == 0 then
		return nil
	end
	local paths: { any } = {}
	for _, path in files do
		table.insert(paths, ui.mono(path) :: any)
	end
	return { title, ui.row(paths) }
end

-- Compaction's expandable Spine card body: the summary as markdown prose,
-- followed by any modified or read file lists.
local function card_body(summary: string, read_files: { string }, modified_files: { string }): any
	local pieces: { any } = { ui.prose(strip_file_tags(summary)) }
	local file_rows: { any } = {}
	local modified = file_row("Modified", modified_files)
	if modified ~= nil then
		table.insert(file_rows, modified)
	end
	local read = file_row("Read", read_files)
	if read ~= nil then
		table.insert(file_rows, read)
	end
	if #file_rows > 0 then
		table.insert(pieces, ui.rule() :: any)
		table.insert(pieces, ui.details(file_rows) :: any)
	end
	return ui.stack(pieces)
end

-- The rewrite to `summary` of what `plan` drops: the summary first, its
-- file lists after it, then the messages kept. It becomes the run's
-- latest compaction.
local function rewrite(
	view: ContextView,
	plan: any,
	summary: string,
	files: any,
	model: CompactionModel,
	env: CompactionEnv,
	says: string?
): any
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
	local keep: { number } = {}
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

-- What the transcript opens with of the latest compaction: how many
-- messages are its summary, the plan of what to summarize past them, and
-- the files the summary carries.
local function planned(view: ContextView, model: CompactionModel, env: CompactionEnv): (number, any, any)
	local record = model.compacted
	local summarized: number = compaction.summarized(view.messages, record)
	local plan = compaction.plan(view.messages, summarized, env.settings.keep_recent_tokens)
	local files = compaction.files(if summarized > 0 then record else nil)
	return summarized, plan, files
end

-- Replaces the older messages with a summary: the history's, and a split
-- turn's start's, merged. Nothing when the cut keeps everything; nil and
-- why when a summary failed.
local function compact(view: ContextView, model: CompactionModel, env: CompactionEnv): (any?, string?)
	local summarized, plan, files = planned(view, model, env)
	if plan == nil then
		return nil, nil
	end
	local previous: string? = if summarized > 0 then model.compacted.summary else nil
	local history = compaction.slice(view.messages, plan.history)
	compaction.extract(files, history)
	local summary: string? = previous or "No prior history."
	if #history > 0 then
		local why: string?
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
	return rewrite(view, plan, summary :: string, files, model, env), nil
end

-- `compact`, the summary asked in the run's own conversation: the
-- messages it drops go as they are, then the prompt. One request covers
-- what a split turn would ask twice.
local function compact_in_context(view: ContextView, model: CompactionModel, env: CompactionEnv): (any?, string?)
	local summarized, plan, files = planned(view, model, env)
	if plan == nil then
		return nil, nil
	end
	compaction.extract(files, compaction.slice(view.messages, { summarized + 1, plan.kept_from - 1 }))
	local answer = heiko.infer({
		task = compaction.in_context_request(summarized > 0),
		conversation = plan.kept_from - 1,
	})
	local summary, why = compaction.summary_of(answer)
	if summary == nil then
		return nil, why
	end
	return rewrite(view, plan, summary, files, model, env, "Compacted while idle"), nil
end

local function elision_says(elided: ElidedSummary): string
	local parts: { string } = {}
	if elided.elided_count > 0 then
		local noun = if elided.elided_count == 1 then "output" else "outputs"
		table.insert(parts, `Elided {elided.elided_count} large tool {noun}`)
	end
	if elided.deduplicated_count > 0 then
		local noun = if elided.deduplicated_count == 1 then "output" else "outputs"
		local verb = if #parts == 0 then "Deduplicated " else "deduplicated "
		table.insert(parts, `{verb}{elided.deduplicated_count} repeated tool {noun}`)
	end
	return `{table.concat(parts, " and ")} (~{elided.tokens_saved} tokens saved)`
end

-- Pass 1: deterministic rule-based elision of stale large tool outputs
-- and duplicate reads outside the `keep_recent_tokens` tail. Returns a
-- rewrite when elision alone brings estimated tokens below the soft
-- threshold; nil otherwise so Pass 2 LLM summarization runs.
local function try_elide(view: ContextView, model: CompactionModel, env: CompactionEnv, window: number): any?
	local summarized, plan = planned(view, model, env)
	if plan == nil then
		return nil
	end
	local settings = env.settings
	local max_chars = settings.elide_tool_output_chars or compaction.ELIDE_TOOL_OUTPUT_CHARS
	local elided: ElidedSummary = compaction.elide(view.messages, summarized + 1, plan.kept_from, max_chars)
	if #elided.texts == 0 then
		return nil
	end
	local tokens_after = math.max(0, view.tokens - elided.tokens_saved)
	if compaction.should_compact(tokens_after, window, settings.reserve_tokens) then
		return nil
	end
	local keep: { number } = {}
	for at = 1, #view.messages do
		table.insert(keep, at)
	end
	local record = {
		stage = "elision",
		elided_count = elided.elided_count,
		deduplicated_count = elided.deduplicated_count,
		tokens_before = view.tokens,
		tokens_after = tokens_after,
		tokens_saved = elided.tokens_saved,
		chars_saved = elided.chars_saved,
		timestamp = heiko.now(env) * 1000,
	}
	local body = ui.stack({
		ui.row({
			ui.metric("Tokens saved", tostring(elided.tokens_saved), { tone = "good" }),
			ui.metric("Elided outputs", tostring(elided.elided_count)),
			ui.metric("Deduplicated", tostring(elided.deduplicated_count)),
		}),
		ui.details({
			{ "Stage", "Deterministic elision (no LLM call)" },
			{ "Characters saved", ui.num(tostring(elided.chars_saved)) },
		}),
	})
	return heiko.rewrite({
		keep = keep,
		texts = array(elided.texts),
		drops_conversation = false,
		details = record,
		says = elision_says(elided),
		body = body,
	})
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
				elide_enabled = { type = "boolean" },
				elide_tool_output_chars = { type = "integer" },
			},
		},
		-- `window` 0 is the model's.
		default = {
			idle = true,
			reserve_tokens = compaction.RESERVE_TOKENS,
			keep_recent_tokens = compaction.KEEP_RECENT_TOKENS,
			window = 0,
			elide_enabled = true,
			elide_tool_output_chars = compaction.ELIDE_TOOL_OUTPUT_CHARS,
		},
		view = function(_settings: CompactionSettings, _model: CompactionModel, _env: CompactionEnv): any
			return ui.stack({
				ui.toggle("idle", "Compact idle chats"),
				ui.toggle("elide_enabled", "Elide old tool outputs first"),
			})
		end,
	},
	-- The effort the run starts at, which its summaries ask at.
	start = function(input: StartInput, model: CompactionModel, _env: CompactionEnv): ()
		model.effort = heiko.values.opt(input.effort)
	end,
	rewrite_context = function(view: ContextView, model: CompactionModel, env: CompactionEnv): any?
		local settings = env.settings
		local window: number? = heiko.compaction.window_of(view, settings)
		local function commit(rewritten: any): any
			model.failures = 0
			model.retry_at = nil
			return rewritten
		end
		if view.trigger == "overflow" or view.trigger == "idle" then
			-- Whoever offers an idle run judged it worth compacting.
			if view.trigger == "idle" and not settings.idle then
				return nil
			end
			local runner = if view.trigger == "overflow" then compact else compact_in_context
			local rewritten, why = runner(view, model, env)
			if why ~= nil then
				error(why, 0)
			end
			return commit(rewritten)
		end
		local due = view.turn >= (model.retry_at or 0)
			and window ~= nil
			and compaction.should_compact(view.tokens, window, settings.reserve_tokens)
		if not due then
			return nil
		end
		if settings.elide_enabled ~= false and window ~= nil then
			local elided = try_elide(view, model, env, window)
			if elided ~= nil then
				return commit(elided)
			end
		end
		local rewritten, why = compact(view, model, env)
		-- A failing summary is not paid for every turn, and a run with no
		-- turn cap is not left uncompacted for good.
		if why ~= nil then
			local failures = (model.failures or 0) + 1
			model.failures = failures
			model.retry_at = compaction.retry_at(view.turn, failures)
			heiko.log(why)
			return nil
		end
		return commit(rewritten)
	end,
	view = function(_model: CompactionModel, _env: CompactionEnv): { [string]: any }
		return { status = ui.status_line("watching the window") }
	end,
})
