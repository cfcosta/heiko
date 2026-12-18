-- Plugin hooks, 4-tool surface, sub-agent read-only gating, background parallel
-- `jobs.memory` compression, `start` wake deduplication, and staleness marks.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local safety = require("safety")
local support = require("test_support")

local MODELS = support.MODELS
local contains = support.contains

t.property("memories written through memory_note zoom and recall across project and user scopes", function(draw)
	local run = t.run({ models = MODELS })
	local word = draw(g.from_regex("^[a-z]{6,10}$"))
	local scope = draw(g.sampled_from({ "project", "repository", "user" }))
	local headline = "Always pass --flag-" .. word .. " when running integration checks"
	local detail = "Verified in CI with token-" .. word .. " on 2026-12-11."
	local reply, data = run:tool("memory_note", {
		text = headline,
		detail = detail,
		scope = scope,
	})
	local expect_user = scope == "user"
	t.equal(heiko.text.starts_with(data.id, "user:"), expect_user, reply)
	local zoomed = run:tool("memory_zoom", { id = data.id })
	t.equal(contains(zoomed, headline), true, zoomed)
	t.equal(contains(zoomed, detail), true, zoomed)
	local recalled = run:tool("memory_recall", { query = word })
	t.equal(contains(recalled, "#" .. data.id), true, recalled)
end, { cases = 40 })

t.case("sub-agents have read-only memory access (wake, zoom, recall allowed; note, forget, distill gated off)", function()
	local shared_store = {}
	local shared_app = {}
	local parent = t.run({
		store = shared_store,
		app_store = shared_app,
		models = MODELS,
		infer = function()
			return "Compressed pair #0-1"
		end,
	})
	parent:tool("memory_note", {
		text = "Use path:$PWD with nix build inside jj workspaces",
		detail = "Plain nix build .#heiko misses untracked files.",
		files = { "flake.nix" },
	})
	parent:tool("memory_note", {
		text = "Never share CARGO_TARGET_DIR with cargo mutants",
	})
	parent:tool("memory_note", {
		text = "Lead answers with the outcome first",
		scope = "user",
	})
	parent:job("memory")

	local infer_calls = 0
	local sub = t.run({
		kind = "sub_agent",
		store = shared_store,
		app_store = shared_app,
		models = MODELS,
		transcript = {
			{ role = "user", text = "Remember to always check everything twice from now on" },
			{ role = "assistant", text = "done", calls = { { id = "c1", name = "bash", args = { cmd = "ls" } } } },
		},
		infer = function()
			infer_calls += 1
			return "should never run"
		end,
	})

	-- Sub-agent wakes with full read-only context (omitting `memory_note` prompt).
	local started = sub:start({ input = "inspect flake", effort = "low" })
	local ctx = started.context[1]
	t.contains(ctx, '<wake scope="project" memories="2">')
	t.contains(ctx, '<wake scope="user" memories="1">')
	t.equal(contains(ctx, "record new durable findings with `memory_note`"), false, ctx)

	-- Sub-agent can zoom and recall freely.
	t.contains(sub:tool("memory_zoom", { id = "0" }), "Plain nix build .#heiko misses untracked files.")
	t.contains(sub:tool("memory_recall", { query = "mutants" }), "CARGO_TARGET_DIR")
	t.contains(sub:tool("memory_recall", { query = "outcome", scope = "user" }), "#user:0")

	-- Sub-agent is structurally refused on `memory_note` and `memory_forget`.
	t.errors(function()
		sub:tool("memory_note", { text = "Sub-agent write attempt" })
	end, "disabled in sub-agents")
	t.errors(function()
		sub:tool("memory_forget", { id = "0-1" })
	end, "disabled in sub-agents")

	-- Sub-agent neither flushes on compaction nor distills at `run_end`.
	sub:rewritten({ drops_conversation = true })
	sub:run_end({ turns = 3 })
	t.equal(infer_calls, 0)
end)

t.case("start emits 1-line cold-start hint when empty (nil for sub-agents), wakes on turn 1, deduplicates on turn 2, and sends only delta on turn 3", function()
	local store = {}
	local app = {}
	local run = t.run({ store = store, app_store = app, models = MODELS })

	-- Empty store -> brief 1-line cold-start hint on turn 1, deduplicated on turn 2.
	local cold = run:start({ input = "hello" })
	t.equal(cold ~= nil, true)
	t.contains(cold.context[1], "memory_note")
	t.equal(run:start({ input = "still empty" }), nil, "cold-start hint is not repeated")

	-- Read-only sub-agents get nil on empty store.
	local empty_sub = t.run({ kind = "sub_agent", store = store, app_store = app, models = MODELS })
	t.equal(empty_sub:start({ input = "hello" }), nil)

	run:tool("memory_note", { text = "Fact zero" })
	run:tool("memory_note", { text = "Fact one" })
	run:tool("memory_note", { text = "User pref zero", scope = "user" })

	-- Turn 1 of a fresh conversation wakes with full project + user cover (mentioning memory_forget).
	local chat = t.run({ store = store, app_store = app, models = MODELS })
	local s1 = chat:start({ input = "first turn" })
	t.equal(s1 ~= nil, true)
	t.contains(s1.context[1], "memory_forget")
	t.contains(s1.context[1], "#0 2026-01-05 Fact zero")
	t.contains(s1.context[1], "#1 2026-01-05 Fact one")
	t.contains(s1.context[1], "#user:0 2026-01-05 User pref zero")

	-- Turn 2 in the same conversation with no new memories injects nothing (100% cache hit).
	t.equal(chat:start({ input = "second turn" }), nil)

	-- After a new memory #2 is appended, Turn 3 injects ONLY the delta #2!
	chat:tool("memory_note", { text = "Fact two added mid-chat" })
	local s3 = chat:start({ input = "third turn" })
	t.equal(s3 ~= nil, true)
	t.contains(s3.context[1], "#2 2026-01-05 Fact two added mid-chat")
	t.equal(contains(s3.context[1], "Fact zero"), false, "already-given prefix is not repeated")
	t.equal(contains(s3.context[1], "User pref zero"), false, "unchanged user scope is not repeated")
end)

t.case("jobs.memory compresses pending blocks in parallel across user and all projects", function()
	local stores = { alpha = {}, beta = {} }
	local app = {}
	local projects = { { id = "alpha", name = "Alpha" }, { id = "beta", name = "Beta" } }

	local alpha = t.run({ project = "alpha", store = stores.alpha, stores = stores, app_store = app, projects = projects, models = MODELS })
	for i = 0, 3 do
		alpha:tool("memory_note", { text = "Alpha fact " .. i })
	end
	alpha:tool("memory_note", { text = "User habit A", scope = "user" })
	alpha:tool("memory_note", { text = "User habit B", scope = "user" })

	local beta = t.run({ project = "beta", store = stores.beta, stores = stores, app_store = app, projects = projects, models = MODELS })
	beta:tool("memory_note", { text = "Beta fact 0" })
	beta:tool("memory_note", { text = "Beta fact 1" })

	local batches = 0
	local worker = t.run({
		project = "alpha",
		store = stores.alpha,
		stores = stores,
		app_store = app,
		projects = projects,
		models = MODELS,
		infer = function(req)
			batches += 1
			t.equal(req.model, "gpt-6-luna")
			t.equal(req.effort, "low")
			return "Summary for " .. support.compress_range(req)
		end,
	})

	-- Tick 1 builds size-2 blocks across user (1), alpha (2), and beta (1);
	-- Tick 2 builds size-4 block on alpha (1). Tick 3 is a zero-LLM no-op!
	worker:job("memory")
	worker:job("memory")
	local after_settle = batches
	t.equal(after_settle, 5)
	worker:job("memory")
	t.equal(batches, after_settle, "settled trees make zero LLM calls on idle ticks")

	-- Waking alpha with wake_lines = 8 (< T not needed when T=4, so set wake_lines overlap via zoom check):
	local zoomed = alpha:tool("memory_zoom", { id = "0-3" })
	t.contains(zoomed, "#0-1 Summary for #0-1")
	t.contains(zoomed, "#2-3 Summary for #2-3")
	local user_zoom = alpha:tool("memory_zoom", { id = "user:0-1" })
	t.contains(user_zoom, "#user:0 2026-01-05 User habit A")
end)

t.case("memory_note validates supersession and redacts secrets while staleness hooks flag touched files", function()
	local run = t.run({ models = MODELS })
	run:tool("memory_note", {
		text = "Pool limit is 8 in FlightPool",
		files = { "src/pool.rs" },
	})
	local rep, data = run:tool("memory_note", {
		text = "Pool limit is 16 per socket in FlightPool",
		files = { "src/pool.rs" },
		supersedes = "#0",
	})
	t.contains(rep, "Saved as #1 (superseding #0")
	t.equal(data.supersedes, 0)

	-- Editing `src/pool.rs` flags active `#1` as stale, leaving superseded `#0` as history.
	run:after_tool_result({ name = "edit", args = { path = "src/pool.rs" } })
	t.contains(run:tool("memory_zoom", { id = "1" }), "May be stale: src/pool.rs was edited")
	t.equal(contains(run:tool("memory_zoom", { id = "0" }), "May be stale"), false)

	-- Secret redaction works end-to-end through `memory_note`.
	local tok = "sk-proj-" .. string.rep("Z", 28)
	local s_rep, s_data = run:tool("memory_note", { text = "Key was " .. tok })
	t.contains(s_rep, "1 secret(s) redacted")
	t.equal(s_data.text, nil, "redacted headline is omitted from tool event details")
	t.contains(run:tool("memory_zoom", { id = "2" }), safety.REDACTED)
end)

t.case("cancelled runs skip run_end distillation", function()
	local asked = 0
	local run = t.run({
		models = MODELS,
		transcript = {
			{ role = "user", text = "Remember to always pass --release from now on" },
			{ role = "assistant", text = "stopping" },
		},
		infer = function()
			asked += 1
			return "saved"
		end,
	})
	run:run_end({ turns = 2, stop = "Cancelled" })
	t.equal(asked, 0)

	run:run_end({ turns = 2, stop = "EndTurn" })
	t.equal(asked, 1)
end)

t.case("actions.forget resolves user: prefix and scope=user without touching project summaries", function()
	local stores = { alpha = {} }
	local app = {}
	local projects = { { id = "alpha", name = "Alpha" } }
	local run = t.run({
		project = "alpha",
		store = stores.alpha,
		stores = stores,
		app_store = app,
		projects = projects,
		models = MODELS,
		infer = function(req)
			return "Compressed " .. support.compress_range(req)
		end,
	})
	for i = 0, 3 do
		run:tool("memory_note", { text = "Project fact " .. i })
		run:tool("memory_note", { text = "User pref " .. i, scope = "user" })
	end
	run:job("memory")
	run:job("memory")

	-- Confirm both scopes have built #0-3 summaries.
	t.contains(run:tool("memory_zoom", { id = "0-3" }), "#0-1 Compressed #0-1")
	t.contains(run:tool("memory_zoom", { id = "user:0-3" }), "#user:0-1 Compressed #0-1")

	-- Forget user:0-1 via prefix while inside project `alpha`.
	run:action("forget", { id = "user:0-1" })
	t.contains(run:tool("memory_zoom", { id = "user:0-3" }), "not compressed yet")
	-- Project #0-3 stays intact!
	t.contains(run:tool("memory_zoom", { id = "0-3" }), "#0-1 Compressed #0-1")

	-- Rebuild user summaries, then forget via explicit `scope = "user"`.
	run:job("memory")
	run:job("memory")
	t.contains(run:tool("memory_zoom", { id = "user:0-3" }), "#user:0-1 Compressed #0-1")
	run:action("forget", { id = "0-3", scope = "user" })
	local user_after = run:app_page_of("notes", { note = "0-3" })
	t.equal(t.ui.has_text(user_after, "Merging in background…"), true)
	t.contains(run:tool("memory_zoom", { id = "0-3" }), "#0-1 Compressed #0-1")
end)

t.case("start refreshes full wake mid-chat once omitted_before settles to 0", function()
	local stores = { alpha = {} }
	local app = {}
	local projects = { { id = "alpha", name = "Alpha" } }
	local run = t.run({
		project = "alpha",
		store = stores.alpha,
		stores = stores,
		app_store = app,
		projects = projects,
		settings = { wake_lines = 8 },
		models = MODELS,
		infer = function(req)
			return "Compressed " .. support.compress_range(req)
		end,
	})

	-- Populate 130 raw entries without running `jobs.memory` so `resolved_cover` caps at 128 (`omitted_before = 2`).
	for i = 0, 129 do
		run:tool("memory_note", { text = "Bulk imported fact " .. i })
	end

	local chat = t.run({
		project = "alpha",
		store = stores.alpha,
		stores = stores,
		app_store = app,
		projects = projects,
		settings = { wake_lines = 8 },
		models = MODELS,
	})
	local s1 = chat:start({ input = "turn 1" })
	t.equal(s1 ~= nil, true)
	t.contains(s1.context[1], "are merging in the background")

	-- While still omitted, Turn 2 does not spam the prompt.
	t.equal(chat:start({ input = "turn 2" }), nil)

	-- Drain background compression until `omitted_before` settles to 0.
	for _ = 1, 40 do
		run:job("memory")
	end

	-- Turn 3 refreshes the full wake cover now that older memories settled!
	local s3 = chat:start({ input = "turn 3" })
	t.equal(s3 ~= nil, true)
	t.equal(contains(s3.context[1], "are merging in the background"), false, s3.context[1])
	t.contains(s3.context[1], "Compressed #0-")

	-- Turn 4 deduplicates again.
	t.equal(chat:start({ input = "turn 4" }), nil)
end)

t.case("external agent runs skip post-run distillation instead of calling another provider", function()
	local inferred = 0
	local run = t.run({
		project = "alpha",
		model = "antigravity/gemini-3-pro",
		external = true,
		models = {
			{ id = "gpt-6-luna", family = "luna", provider = "heiko-chatgpt", efforts = { "low", "medium" } },
			{ id = "antigravity/gemini-3-pro", provider = "heiko-antigravity", efforts = { "low", "medium" } },
		},
		transcript = {
			{ role = "user", text = "Please remember this convention for future work." },
			{ role = "assistant", text = "Got it, noted." },
		},
		infer = function()
			inferred += 1
			error("ChatGPT usage limit reached until tomorrow")
		end,
	})
	run:run_end({ stop = "Stop", turns = 2 })
	t.equal(inferred, 0)
	t.equal(run:view().notes, {})
end)

t.case("non-ChatGPT runs keep memory distillation on their own provider", function()
	local requested_models = {}
	local run = t.run({
		project = "alpha",
		model = "google/gemini-3-flash",
		models = {
			{ id = "gpt-6-luna", family = "luna", provider = "heiko-chatgpt", efforts = { "low", "medium" } },
			{ id = "google/gemini-3-flash", provider = "heiko-google", efforts = { "low", "medium" } },
		},
		transcript = {
			{ role = "user", text = "Please remember this convention for future work." },
			{ role = "assistant", text = "Got it, noted." },
		},
		infer = function(req)
			table.insert(requested_models, req.model or "chat")
			return "nothing to save"
		end,
	})
	run:run_end({ stop = "Stop", turns = 2 })
	t.equal(requested_models, { "chat" })
end)
