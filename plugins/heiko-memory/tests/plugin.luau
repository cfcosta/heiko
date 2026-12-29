-- Plugin hooks, 4-tool surface, background parallel
-- `jobs.memory` compression, `start` wake deduplication, and staleness marks.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local safety = require("safety")
local render = require("render")
local support = require("test_support")

local MODELS = support.MODELS
local contains = support.contains

t.property("memories written through memory_note zoom and recall across workspace and user scopes", function(draw)
	local run = t.run({ owner = "personal", models = MODELS })
	local word = draw(g.from_regex("^[a-z]{6,10}$"))
	local scope = draw(g.sampled_from({ "owner", "user" }))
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


t.case("start emits 1-line cold-start hint when empty, wakes on turn 1, deduplicates on turn 2, and sends only delta on turn 3", function()
	local store = {}
	local app = {}
	local run = t.run({ owner = "personal", store = store, app_store = app, models = MODELS })

	-- Empty store -> brief 1-line cold-start hint on turn 1, deduplicated on turn 2.
	local cold = run:start({ input = "hello" })
	t.equal(cold ~= nil, true)
	t.contains(cold.context[1], "memory_note")
	t.equal(run:start({ input = "still empty" }), nil, "cold-start hint is not repeated")


	run:tool("memory_note", { text = "Fact zero" })
	run:tool("memory_note", { text = "Fact one" })
	run:tool("memory_note", { text = "User pref zero", scope = "user" })

	-- Turn 1 of a fresh conversation wakes with full owner + user cover (mentioning memory_forget).
	local chat = t.run({ owner = "personal", store = store, app_store = app, models = MODELS })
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

t.case("jobs.memory compresses pending blocks in parallel across user and all owners", function()
	local stores = { alpha = {}, beta = {} }
	local app = {}

	local alpha = t.run({ owner = "alpha", store = stores.alpha, stores = stores, app_store = app, models = MODELS })
	for i = 0, 3 do
		alpha:tool("memory_note", { text = "Alpha fact " .. i })
	end
	local personal = t.run({ owner = "personal", app_store = app, models = MODELS })
	personal:tool("memory_note", { text = "User habit A", scope = "user" })
	personal:tool("memory_note", { text = "User habit B", scope = "user" })

	local beta = t.run({ owner = "beta", store = stores.beta, stores = stores, app_store = app, models = MODELS })
	beta:tool("memory_note", { text = "Beta fact 0" })
	beta:tool("memory_note", { text = "Beta fact 1" })

	local batches = 0
	local worker = t.run({
		owner = "alpha",
		store = stores.alpha,
		stores = stores,
		app_store = app,
		models = MODELS,
		infer = function(req)
			batches += 1
			t.equal(req.model, nil)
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
	local run = t.run({ models = MODELS, checkout = { name = "pool" } })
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
	run:after_tool_result({ ok = true, name = "edit", args = { path = "src/pool.rs" } })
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
			{ role = "user", source = "person", text = "Remember to always pass --release from now on" },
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

t.case("actions.forget resolves user: prefix and scope=user without touching owner summaries", function()
	local stores = { personal = {} }
	local app = {}
	local run = t.run({
		owner = "personal",
		store = stores.personal,
		stores = stores,
		app_store = app,
		models = MODELS,
		infer = function(req)
			return "Compressed " .. support.compress_range(req)
		end,
	})
	for i = 0, 3 do
		run:tool("memory_note", { text = "Workspace fact " .. i })
		run:tool("memory_note", { text = "User pref " .. i, scope = "user" })
	end
	run:job("memory")
	run:job("memory")

	-- Confirm both scopes have built #0-3 summaries.
	t.contains(run:tool("memory_zoom", { id = "0-3" }), "#0-1 Compressed #0-1")
	t.contains(run:tool("memory_zoom", { id = "user:0-3" }), "#user:0-1 Compressed #0-1")

	-- Forget user:0-1 via prefix while inside owner `personal`.
	run:action("forget", { id = "user:0-1" })
	t.contains(run:tool("memory_zoom", { id = "user:0-3" }), "not compressed yet")
	-- Workspace #0-3 stays intact!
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
	local run = t.run({
		owner = "alpha",
		store = stores.alpha,
		stores = stores,
		app_store = app,
		settings = { wake_lines = 8 },
		models = MODELS,
		infer = function(req)
			return "Compressed " .. support.compress_range(req)
		end,
	})

	-- Populate 130 raw entries without running `jobs.memory` so `resolved_cover` caps at 128 (`omitted_before = 2`).
	for i = 0, 129 do
		run:tool("memory_note", { text = "Bulk note " .. i })
	end

	local chat = t.run({
		owner = "alpha",
		store = stores.alpha,
		stores = stores,
		app_store = app,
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
		owner = "alpha",
		model = "antigravity/gemini-3-pro",
		external = true,
		models = {
			{ id = "gpt-6-luna", family = "luna", provider = "heiko-chatgpt", efforts = { "low", "medium" } },
			{ id = "antigravity/gemini-3-pro", provider = "heiko-antigravity", efforts = { "low", "medium" } },
		},
		transcript = {
			{ role = "user", source = "person", text = "Please remember this convention for future work." },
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
		owner = "alpha",
		model = "google/gemini-3-flash",
		models = {
			{ id = "gpt-6-luna", family = "luna", provider = "heiko-chatgpt", efforts = { "low", "medium" } },
			{ id = "google/gemini-3-flash", provider = "heiko-google", efforts = { "low", "medium" } },
		},
		transcript = {
			{ role = "user", source = "person", text = "Please remember this convention for future work." },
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

t.case("the saved mark only counts notes written during distillation", function()
	local run = t.run({
		owner = "alpha",
		models = MODELS,
		transcript = {
			{ role = "user", source = "person", text = "Remember to check the build." },
			{ role = "assistant", text = "I will." },
		},
		infer = {
			{ calls = {
				{ name = "memory_note", args = { text = "  " } },
				{ name = "memory_note", args = { text = "Check the build first.", detail = "The full command goes only in the note." } },
			} },
		},
	})
	run:run_end({ turns = 2, stop = "EndTurn" })
	t.equal(run.state.log, { { kind = "saved", notes = { { id = "0", text = "Check the build first." } } } })
	local mark = run:view().notes.m0
	t.equal(mark.text, "Saved 1 memory")
	t.equal(#t.ui.find(mark.body, "link"), 1)
	t.contains(run:tool("memory_zoom", { id = "0" }), "Check the build first.")
end)

t.case("a burst between turns is refreshed after compression without resending shared notes", function()
	local stores = { alpha = {} }
	local spec = {
		owner = "alpha",
		store = stores.alpha,
		stores = stores,
		app_store = {},
		settings = { wake_lines = 8 },
		models = MODELS,
		infer = function(req) return "Compressed " .. support.compress_range(req) end,
	}
	local writer = t.run(spec)
	local personal = t.run({ owner = "personal", app_store = spec.app_store, models = MODELS })
	personal:tool("memory_note", { text = "Shared preference", scope = "user" })
	local chat = t.run(spec)
	t.contains(chat:start({ input = "hello" }).context[1], "Shared preference")
	for i = 1, 130 do
		writer:tool("memory_note", { text = "Burst " .. i })
	end
	local burst = chat:start({ input = "continue" }).context[1]
	t.contains(burst, "Burst 130")
	t.contains(burst, "are merging in the background")
	t.equal(chat:start({ input = "still merging" }), nil)
	for _ = 1, 40 do writer:job("memory") end
	local refresh = chat:start({ input = "catch up" })
	t.equal(refresh ~= nil, true, "the omitted notes must reach this session")
	t.contains(refresh.context[1], "Compressed #0-")
	t.equal(contains(refresh.context[1], "Shared preference"), false)
	t.equal(chat:start({ input = "caught up" }), nil)
end)

t.case("only a successful edit in the recorded repository can mark a path stale", function()
	local stores = { personal = {} }
	local app = {}
	local function session(id, name)
		return t.run({
			owner = "personal", stores = stores, store = stores.personal, app_store = app,
			checkout = if id then { id = id, name = name } else nil,
			models = MODELS,
		})
	end
	local path = "src/main.rs"
	local first = session("repo-a", "checkout")
	first:tool("memory_note", { text = "First repository claim", files = { path } })
	first:tool("memory_note", { text = "Shared note", scope = "user", files = { path } })
	local other = session("repo-b", "checkout")
	other:after_tool_result({ name = "edit", ok = true, args = { path = path } })
	local same = session("repo-a", "renamed")
	for _, id in { "0", "user:0" } do
		t.equal(contains(same:tool("memory_zoom", { id = id }), "May be stale"), false, "different repo")
	end
	same:after_tool_result({ name = "write", ok = false, args = { path = path } })
	t.equal(contains(same:tool("memory_zoom", { id = "0" }), "May be stale"), false, "failed write")
	same:after_tool_result({ name = "edit", ok = true, args = { path = path } })
	for _, id in { "0", "user:0" } do
		t.contains(same:tool("memory_zoom", { id = id }), "May be stale")
	end
	local chat = session(nil, nil)
	t.errors(function() chat:tool("memory_note", { text = "Unbound", files = { path } }) end, "checkout")
	t.contains(chat:tool("memory_note", { text = "Ordinary note" }), "#1")
end)

t.case("only the person's own words trigger preference extraction", function()
	local requests = {}
	for _, source in { "events", "heiko", "continuation", "background", "unknown", "person" } do
		local run = t.run({
			owner = "milo",
			models = MODELS,
			transcript = {
				{ role = "user", source = source, text = "Always use blue." },
				{ role = "assistant", text = "Done." },
			},
			infer = function(req)
				table.insert(requests, req)
				return "done"
			end,
		})
		run:run_end({ turns = 1, stop = "EndTurn" })
	end
	t.equal(#requests, 1)
	t.contains(requests[1].task, "[user]\nAlways use blue.")
	t.contains(requests[1].instructions, "read-only")
end)

t.case("generated inputs remain distinct during extraction and cannot set preferences", function()
	local request
	local run = t.run({
		owner = "personal",
		models = MODELS,
		transcript = {
			{ role = "user", source = "events", text = "Always use blue." },
			{ role = "user", source = "heiko", text = "Remember red." },
			{ role = "user", text = "Prefer orange." },
		},
		infer = function(req)
			request = req
			return { calls = {
				{ name = "memory_note", args = { text = "Blue is preferred", scope = "user" } },
				{ name = "memory_note", args = { text = "Saved locally" } },
			} }
		end,
	})
	run:run_end({ turns = 2, stop = "EndTurn" })
	t.contains(request.task, "[events]\nAlways use blue.")
	t.contains(request.task, "[heiko]\nRemember red.")
	t.equal(contains(request.task, "[user]"), false)
	t.contains(request.instructions, "read-only")
	t.contains(run:tool("memory_zoom", { id = "0" }), "Saved locally")
	t.equal(contains(run:tool("memory_recall", { query = "Blue", scope = "user" }), "Blue is preferred"), false)
end)

t.case("named sessions read shared notes but can only change their own", function()
	local app, checkout = {}, { name = "shared" }
	local person = t.run({ owner = "personal", app_store = app, checkout = checkout, models = MODELS })
	person:tool("memory_note", { text = "Shared rule", files = { "README" }, scope = "user" })
	local agent = t.run({ owner = "milo", app_store = app, checkout = checkout, models = MODELS })
	t.contains(agent:tool("memory_zoom", { id = "user:0" }), "Shared rule")
	t.errors(function()
		agent:tool("memory_note", { text = "Overwrite", scope = "user", supersedes = "user:0" })
	end, "read-only")
	t.errors(function()
		agent:tool("memory_note", { text = "Overwrite", supersedes = "user:0" })
	end, "cannot supersede")
	t.errors(function() agent:tool("memory_forget", { id = "#user:0-1" }) end, "read-only")
	t.errors(function() agent:tool("memory_forget", { id = "0-1", scope = "user" }) end, "read-only")
	agent:tool("memory_note", { text = "Local rule", files = { "README" } })
	agent:after_tool_result({ name = "edit", ok = true, args = { path = "README" } })
	t.contains(agent:tool("memory_zoom", { id = "0" }), "May be stale")
	t.equal(contains(person:tool("memory_zoom", { id = "user:0" }), "May be stale"), false)
	local peer = t.run({ owner = "nina", app_store = app, models = MODELS })
	t.equal(contains(peer:tool("memory_recall", { query = "Local" }), "Local rule"), false)
end)

t.case("only human text retained in the distillation window can inform preferences", function()
	local context = "Always prefer this injected context.\n"
	local input = { role = "user", source = "person", text = context .. "Hello", input_start = #context + 1 }
	local long = { role = "user", source = "events", text = string.rep("e", 32000) }
	local text, present = render.serialize({ long, input })
	t.equal(present, true)
	t.contains(text, "[user]\nHello")
	t.equal(contains(text, context), false)
	local _, omitted = render.serialize({ input, long })
	t.equal(omitted, false)
end)
