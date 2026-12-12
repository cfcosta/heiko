-- `heiko.store`, `heiko.decide`, `heiko.infer` and `heiko.now`: what a hook
-- awaits, called as a hook calls it, on the harness's fakes.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen

t.case("the store reads what it wrote, once the step ended", function()
	local run = t.run({})
	run:call(function()
		heiko.store.put("a/1", { n = 1 })
		heiko.store.put("a/2", { n = 2 })
		heiko.store.put("b/1", "other")
	end)
	t.equal(run:call(function()
		return heiko.store.get("a/1")
	end), { n = 1 })
	t.equal(run:call(function()
		return heiko.store.get("nothing")
	end), nil)
	local listed = run:call(function()
		return heiko.store.list("a/")
	end)
	t.equal(#listed, 2)
	t.equal({ listed[1].key, listed[2].key }, { "a/1", "a/2" })
	run:call(function()
		heiko.store.delete("a/1")
	end)
	t.equal(run:call(function()
		return heiko.store.get("a/1")
	end), nil)
end)

t.case("get_many, range list, search, and store.app work together", function()
	local run = t.run({})
	run:call(function()
		heiko.store.put("log:0000", { id = 0, search = "#0 2026-12-01 alpha flake build" })
		heiko.store.put("log:0001", { id = 1, search = "#1 2026-12-02 beta nextest release" })
		heiko.store.put("log:0002", { id = 2, search = "#2 2026-12-03 gamma flake lock" })
		heiko.store.app.put("log:0000", { id = 0, search = "#0 2026-12-01 user prefers dark theme" })
	end)
	local many = run:call(function()
		return heiko.store.get_many({ "log:0000", "log:0002", "log:9999" })
	end)
	t.equal(many["log:0000"].id, 0)
	t.equal(many["log:0002"].id, 2)
	t.equal(many["log:9999"], nil)

	local rev = run:call(function()
		return heiko.store.list("log:", { from = "log:0001", limit = 2, reverse = true })
	end)
	t.equal(#rev, 2)
	t.equal({ rev[1].key, rev[2].key }, { "log:0002", "log:0001" })

	local bm25 = run:call(function()
		return heiko.store.search("log:", "nextest release", { limit = 5 })
	end)
	t.equal(#bm25, 1)
	t.equal(bm25[1].key, "log:0001")

	local rx = run:call(function()
		return heiko.store.search("log:", "^#[02] ", { regex = true, limit = 5 })
	end)
	t.equal(#rx, 2)
	t.equal({ rx[1].key, rx[2].key }, { "log:0002", "log:0000" })

	local app_hits = run:call(function()
		return heiko.store.app.search("log:", "dark theme", { limit = 5 })
	end)
	t.equal(#app_hits, 1)
	t.equal(app_hits[1].value.id, 0)
end)

t.case("bump counts each change, from none", function()
	local run = t.run({})
	for n = 1, 3 do
		run:call(function()
			heiko.store.bump()
		end)
		t.equal(run:call(function()
			return heiko.store.get("rev")
		end), n)
	end
end)

t.property("the store holds the last value put under each key", function(draw)
	local run = t.run({})
	local model = {}
	for _ = 1, draw(g.integers({ min = 1, max = 12 })) do
		local key = draw(g.from_regex("[a-c]"))
		if draw(g.booleans()) then
			local value = draw(g.integers({ min = 0, max = 9 }))
			model[key] = value
			run:call(function()
				heiko.store.put(key, value)
			end)
		else
			model[key] = nil
			run:call(function()
				heiko.store.delete(key)
			end)
		end
		for _, name in ipairs({ "a", "b", "c" }) do
			t.equal(run:call(function()
				return heiko.store.get(name)
			end), model[name], name)
		end
	end
end)

t.case("The decider's answers come with what they cost", function()
	local asked
	local run = t.run({
		decide = {
			ask = function(request)
				asked = request
				return { met = { probability = 0.9 } }, 0.002
			end,
		},
	})
	local request = { state = { x = 1 }, questions = { met = { kind = "predicate", question = "Is it met?" } } }
	t.equal(run:call(function()
		return { heiko.decide.ask(request) }
	end), { { met = { probability = 0.9 } }, 0.002 })
	t.equal(asked.questions.met.kind, "predicate")
end)

t.case("The decider failing is nil and why, not an error", function()
	local run = t.run({
		decide = {
			ask = function()
				error("The decider answered 503", 0)
			end,
		},
	})
	local got = run:call(function()
		local answers, why = heiko.decide.ask({ questions = {} })
		return { answers == nil, why }
	end)
	t.equal(got[1], true)
	t.equal(string.find(got[2], "503", 1, true) ~= nil, true, got[2])
end)

t.case("scores are each question's probability, in the order asked", function()
	local run = t.run({
		decide = {
			ask = function()
				return { a = { probability = 0.25 }, b = { probability = 0.75 } }, 0.001
			end,
		},
	})
	t.equal(run:call(function()
		return { heiko.decide.scores({ questions = {} }, { "b", "a" }) }
	end), { { 0.75, 0.25 }, 0.001 })
	-- One it left out, or answered without a probability, is no score.
	local missing = run:call(function()
		local scores, why = heiko.decide.scores({ questions = {} }, { "a", "c" })
		return { scores == nil, why }
	end)
	t.equal(missing, { true, "The decider gave no answer to c" })
end)

t.case("the model's answer is its envelope, and a refusal says why", function()
	local answers = {
		{ ok = true, value = "a summary" },
		{ ok = false, error = "refused", reason = "policy" },
	}
	local asked = 0
	local run = t.run({
		infer = function()
			asked += 1
			return answers[asked]
		end,
	})
	t.equal(run:call(function()
		return heiko.infer({ task = "summarize" })
	end), { ok = true, value = "a summary" })
	local refused = run:call(function()
		return heiko.infer({ task = "summarize" })
	end)
	t.equal(refused.ok, false)
	t.equal(refused.error, "refused")
	t.equal(refused.reason, "policy")
end)

t.case("now is the step's time, which a test sets", function()
	local run = t.run({})
	run:at("2026-11-15T10:00:00Z")
	local first = run:call(function(_, env)
		return heiko.now(env)
	end)
	run:at("2026-11-15T10:00:30Z")
	local second = run:call(function(_, env)
		return heiko.now(env)
	end)
	t.equal(second - first, 30)
end)

t.case("store.transact commits atomically and store.bump returns the new count", function()
	local run = t.run({})
	local got = run:call(function()
		local n1 = heiko.store.bump()
		local n2 = heiko.store.bump("seq", 5)
		local n3 = heiko.store.transact(function(tx)
			local cur = tx.get("seq") or 0
			tx.put("seq", cur + 2)
			return cur + 2
		end)
		return { n1, n2, n3, heiko.store.get("rev"), heiko.store.get("seq") }
	end)
	t.equal(got, { 1, 5, 7, 1, 7 })
end)

t.case("infer_all and decide.scores_all batch requests in parallel", function()
	local run = t.run({
		infer = function(req)
			if req.task == "fail" then
				return { ok = false, error = "refused", reason = "policy" }
			end
			return { ok = true, value = "ok:" .. req.task }
		end,
		decide = {
			ask = function(req)
				return { q = { probability = req.state.p } }, 0.01
			end,
		},
	})
	local inferred = run:call(function()
		return heiko.infer_all({ { task = "a" }, { task = "fail" } })
	end)
	t.equal(inferred, {
		{ ok = true, value = "ok:a" },
		{ ok = false, error = "refused", reason = "policy" },
	})
	local decided = run:call(function()
		return heiko.decide.scores_all({
			{ request = { state = { p = 0.2 }, questions = {} }, ids = { "q" } },
			{ request = { state = { p = 0.8 }, questions = {} }, ids = { "q" } },
		})
	end)
	t.equal(decided, {
		{ scores = { 0.2 }, cost = 0.01 },
		{ scores = { 0.8 }, cost = 0.01 },
	})
end)

t.case("store.transact handles in-place mutation, cached nil reads, and read-your-writes list", function()
	local run = t.run({ store = { ["item/1"] = { done = false, tags = array({}) }, ["item/2"] = { done = false } } })
	local listed = run:call(function()
		return heiko.store.transact(function(tx)
			-- Mutating the table returned by tx.get in place must not corrupt CAS expect.
			local first = tx.get("item/1")
			first.done = true
			table.insert(first.tags, "urgent")
			tx.put("item/1", first)
			-- Repeated absent read stays nil without corrupting expect.
			t.equal(tx.get("item/missing"), nil)
			t.equal(tx.get("item/missing"), nil)
			-- Buffered puts and deletes appear in tx.list in sorted key order.
			tx.put("item/3", { done = true })
			tx.delete("item/2")
			local entries = tx.list("item/")
			t.equal(heiko.values.is_array(entries), true)
			return entries
		end)
	end)
	t.equal(listed, {
		{ key = "item/1", value = { done = true, tags = array({ "urgent" }) } },
		{ key = "item/3", value = { done = true } },
	})
	t.equal(run:call(function()
		return heiko.store.get("item/1")
	end), { done = true, tags = array({ "urgent" }) })
	t.equal(run:call(function()
		return heiko.store.get("item/2")
	end), nil)
	t.equal(run:call(function()
		return heiko.store.get("item/3")
	end), { done = true })
end)

t.case("store.transact retries cleanly on concurrent writes and rejects infer_all with tools", function()
	local shared = { counter = { n = 1 } }
	local r1 = t.run({ store = shared })
	local attempts = 0
	local got = r1:call(function()
		return heiko.store.transact(function(tx)
			attempts += 1
			local cur = tx.get("counter")
			if attempts == 1 then
				-- Simulate a concurrent commit updating the key before ours.
				shared.counter = { n = 10 }
			end
			cur.n += 1
			tx.put("counter", cur)
			return cur.n
		end)
	end)
	t.equal(attempts, 2)
	t.equal(got, 11)
	t.equal(shared.counter, { n = 11 })

	-- infer_all must fail loudly when given a `tools` request instead of silently
	-- bypassing the multi-round tool loop.
	local ok, err = pcall(function()
		r1:call(function()
			return heiko.infer_all({ { task = "x", tools = { "foo" } } })
		end)
	end)
	t.equal(ok, false)
	t.equal(string.find(tostring(err), "tools", 1, true) ~= nil, true, tostring(err))
end)

t.case("decide.scores and scores_all reject out-of-range probabilities and preserve array/cost", function()
	local run = t.run({
		decide = {
			ask = function(req)
				if req.state and req.state.bad then
					return { q = { probability = 1.5 } }, 0.02
				end
				return {}, 0.01
			end,
		},
	})
	-- Empty ids list still returns an array-marked table.
	local empty_scores = run:call(function()
		local s = heiko.decide.scores({ state = {}, questions = {} }, {})
		return heiko.values.is_array(s)
	end)
	t.equal(empty_scores, true)
	-- Out-of-range probability fails scores() and preserves cost in scores_all().
	local bad = run:call(function()
		local s, why = heiko.decide.scores({ state = { bad = true }, questions = {} }, { "q" })
		return { s == nil, why }
	end)
	t.equal(bad[1], true)
	t.equal(string.find(bad[2], "out-of-range", 1, true) ~= nil, true, bad[2])
	local batch = run:call(function()
		return heiko.decide.scores_all({
			{ request = { state = { bad = true }, questions = {} }, ids = { "q" } },
		})
	end)
	t.equal(batch[1].scores, nil)
	t.equal(batch[1].cost, 0.02)
	t.equal(string.find(batch[1].error, "out-of-range", 1, true) ~= nil, true, batch[1].error)
end)

t.property("store.transact matches a pure table oracle across reads, in-place edits, deletes, and prefix lists", function(draw)
	local run = t.run({})
	local oracle = {}
	local keys = { "a/1", "a/2", "b/1", "b/2" }
	local ops = draw(g.lists(g.records({
		kind = g.sampled_from({ "get_mut", "put", "delete", "list" }),
		key = g.sampled_from(keys),
		prefix = g.sampled_from({ "", "a/", "b/" }),
		val = g.integers({ min = 0, max = 9 }),
	}), { min = 1, max = 10 }))

	local tx_lists = run:call(function()
		return heiko.store.transact(function(tx)
			local seen_lists = {}
			for i, op in ipairs(ops) do
				if op.kind == "get_mut" then
					local cur = tx.get(op.key)
					if cur ~= nil then
						cur.n = op.val
						tx.put(op.key, cur)
					end
				elseif op.kind == "put" then
					tx.put(op.key, { n = op.val })
				elseif op.kind == "delete" then
					tx.delete(op.key)
				elseif op.kind == "list" then
					seen_lists[i] = tx.list(op.prefix)
				end
			end
			return seen_lists
		end)
	end)

	for i, op in ipairs(ops) do
		if op.kind == "get_mut" then
			if oracle[op.key] ~= nil then
				oracle[op.key] = { n = op.val }
			end
		elseif op.kind == "put" then
			oracle[op.key] = { n = op.val }
		elseif op.kind == "delete" then
			oracle[op.key] = nil
		elseif op.kind == "list" then
			local want = array({})
			for _, k in ipairs(keys) do
				if oracle[k] ~= nil and string.sub(k, 1, #op.prefix) == op.prefix then
					table.insert(want, { key = k, value = oracle[k] })
				end
			end
			t.equal(tx_lists[i], want, "list at op " .. i)
		end
	end
	for _, k in ipairs(keys) do
		t.equal(run:call(function()
			return heiko.store.get(k)
		end), oracle[k], "final " .. k)
	end
end, { cases = 60 })

t.case("store.transact handles tx.delete before tx.get and errors when attempts exhaust", function()
	local run = t.run({ store = { k = 10 } })
	-- Deleting a key before reading it in the same transaction sees nil and
	-- deletes it on commit.
	local saw = run:call(function()
		return heiko.store.transact(function(tx)
			tx.delete("k")
			return tx.get("k")
		end)
	end)
	t.equal(saw, nil)
	t.equal(run:call(function()
		return heiko.store.get("k")
	end), nil)

	-- Exhausting attempts raises a clear conflict error.
	local ok, err = pcall(function()
		run:call(function()
			local orig_commit = heiko.store.commit
			-- Use a custom hook that always conflicts via opts.attempts = 2
			-- by writing directly through the underlying store inside fn.
			return heiko.store.transact(function(tx)
				local cur = tx.get("race") or 0
				-- Simulate a concurrent writer advancing `race` before commit.
				heiko.store.put("race", cur + 100)
				tx.put("race", cur + 1)
			end, { attempts = 2 })
		end)
	end)
	t.equal(ok, false, "must fail when CAS attempts exhaust")
	t.equal(string.find(tostring(err), "conflicted after 2 attempts", 1, true) ~= nil, true, tostring(err))
end)

-- Found by the issues' store model: the person confirmed a move as a
-- run deleted its issue. The confirm listed the moves, the delete went
-- in, and the confirm then found no issue for the move it had listed:
-- it failed with "there is no issue", a store that never was.
t.case("store.transact runs again, rather than fail, when what it read changed under it", function()
	local shared = {
		["issue/is-a"] = { id = "is-a" },
		["move/is-a"] = { id = "mv-1", issue = "is-a" },
	}
	local run = t.run({ store = shared })
	local attempts = 0
	local got = run:call(function()
		return heiko.store.transact(function(tx)
			attempts += 1
			local moves = tx.list("move/")
			if attempts == 1 then
				-- Another hook deletes the issue, and its move with it.
				shared["issue/is-a"] = nil
				shared["move/is-a"] = nil
			end
			if #moves == 0 then
				return "no move"
			end
			if tx.get("issue/" .. moves[1].value.issue) == nil then
				error("there is no issue " .. moves[1].value.issue, 0)
			end
			return "confirmed"
		end)
	end)
	t.equal(got, "no move")
	t.equal(attempts, 2)

	-- An error from reads that still hold is the transaction's own.
	local ok, err = pcall(function()
		run:call(function()
			return heiko.store.transact(function(tx)
				tx.get("issue/is-a")
				error("there is no issue is-a", 0)
			end)
		end)
	end)
	t.equal(ok, false)
	t.equal(string.find(tostring(err), "there is no issue is-a", 1, true) ~= nil, true, tostring(err))
end)

-- Another hook keeps `pair/a` and `pair/b` equal, writing both between
-- any two of a transaction's reads: whatever the transaction gives, a
-- value, an error or a write, comes from a store where they are equal.
t.property("store.transact only ever answers from a store that was", function(draw)
	local shared = { ["pair/a"] = 0, ["pair/b"] = 0 }
	local run = t.run({ store = shared })
	local reads = draw(g.lists(g.sampled_from({ "a", "b", "list" }), { min = 2, max = 6 }))
	local at = draw(g.integers({ min = 1, max = #reads }))
	local writes = draw(g.booleans())
	local raises = draw(g.booleans())
	local attempts = 0
	local ok, got = pcall(function()
		return run:call(function()
			return heiko.store.transact(function(tx)
				attempts += 1
				local seen = {}
				for i, read in ipairs(reads) do
					if attempts == 1 and i == at then
						shared["pair/a"] += 1
						shared["pair/b"] += 1
					end
					if read == "list" then
						for _, entry in ipairs(tx.list("pair/")) do
							seen[entry.key] = entry.value
						end
					else
						seen["pair/" .. read] = tx.get("pair/" .. read)
					end
				end
				local a, b = seen["pair/a"], seen["pair/b"]
				if a ~= nil and b ~= nil and a ~= b then
					error("torn: " .. a .. " and " .. b, 0)
				end
				local n = a or b
				if raises then
					error("refused at " .. n, 0)
				end
				if writes then
					tx.put("pair/a", n + 10)
					tx.put("pair/b", n + 10)
				end
				return n
			end)
		end)
	end)
	if raises then
		t.equal(ok, false)
		t.equal(tostring(got), "refused at 1")
	else
		t.equal(ok, true, tostring(got))
		t.equal(got, 1)
	end
	t.equal(shared["pair/a"], shared["pair/b"])
end, { cases = 80 })

t.hooks("concurrent store.bump calls are linearizable under interleaving", {
	run = {
		decide = {
			ask = function()
				return {}, 0
			end,
		},
	},
	hooks = {
		bump = function(run, _, world)
			run:call(function()
				heiko.store.bump("n", 1)
			end)
			world.bumps = (world.bumps or 0) + 1
		end,
	},
	invariant = function(world)
		local n = world.run:call(function()
			return heiko.store.get("n")
		end) or 0
		t.equal(n, world.bumps or 0, "final counter equals total completed bumps")
	end,
	steps = 15,
}, { cases = 40 })

t.case("heiko.try, heiko.files, heiko.http, heiko.time, and heiko.now_ms work end-to-end", function()
	local run = t.run({
		now = "2026-11-15T10:00:00Z",
		offset = -3 * 3600,
		files = { ["notes.md"] = "hello" },
		roots = { data = "d" },
		http = function(req)
			if req.url == "https://example.com/fail" then
				error("network down", 0)
			end
			return { status = 200, json = { ok = true } }
		end,
	})
	-- heiko.now_ms and heiko.time.*
	local clock_got = run:call(function(_, env)
		local ms = heiko.now_ms(env)
		local formatted = heiko.time.format(heiko.now(env))
		local parsed = heiko.time.parse(formatted)
		local dur = heiko.time.duration("90m")
		return { ms = ms, formatted = formatted, parsed = parsed, dur = dur }
	end)
	t.equal(clock_got.ms, clock_got.parsed * 1000)
	t.equal(clock_got.formatted, "2026-11-15 07:00")
	t.equal(clock_got.dur, 5400)

	-- heiko.files and heiko.try
	local file_got = run:call(function()
		local content = heiko.files.read("notes.md")
		local ok_missing, err_missing = heiko.try(heiko.cmd.files.read("missing.md"))
		heiko.files.write("d/heiko-std/out.txt", "saved")
		local written = heiko.files.read("d/heiko-std/out.txt")
		return { content = content, ok_missing = ok_missing, has_err = type(err_missing) == "string", written = written }
	end)
	t.equal(file_got, { content = "hello", ok_missing = false, has_err = true, written = "saved" })

	-- heiko.http.request returns (res, nil) or (nil, err)
	local http_got = run:call(function()
		local res, err1 = heiko.http.request({ url = "https://example.com/ok" })
		local bad, err2 = heiko.http.request({ url = "https://example.com/fail" })
		return { status = res.status, ok = res.json.ok, err1 = err1, bad = bad, err2 = err2 }
	end)
	t.equal(http_got.status, 200)
	t.equal(http_got.ok, true)
	t.equal(http_got.err1, nil)
	t.equal(http_got.bad, nil)
	t.equal(string.find(http_got.err2, "network down", 1, true) ~= nil, true, http_got.err2)
end)

t.case("store CAS distinguishes {} from array({}), tx.bump updates atomically, and store.projects lists projects", function()
	local run = t.run({
		store = { items = array({}) },
		stores = {
			beta = {},
		},
		project = "alpha",
	})
	local got = run:call(function()
		-- Expecting `{}` when the store holds `array({})` must fail CAS.
		local wrong = heiko.store.commit({
			expect = { items = {} },
			put = { items = { "x" } },
		})
		local right = heiko.store.commit({
			expect = { items = array({}) },
			put = { items = array({ "x" }) },
		})
		local rev = heiko.store.transact(function(tx)
			tx.put("doc", { ok = true })
			local r1 = tx.bump()
			local r2 = tx.bump("rev", 2)
			return { r1, r2 }
		end)
		return { wrong = wrong, right = right, rev = rev, stored_rev = heiko.store.get("rev") }
	end)
	t.errors(function()
		run:call(function()
			return heiko.store.projects()
		end)
	end, "only a job reaches every project")
	local projects = run:job("list_projects")
	t.equal(got.wrong, false, "CAS must reject {} when key holds array({})")
	t.equal(got.right, true, "CAS succeeds when array({}) matches")
	t.equal(got.rev, { 1, 3 })
	t.equal(got.stored_rev, 3)
	t.equal(#projects, 2)
end)

t.case("t.run shallow-merges partial settings over plugin.settings.default", function()
	local partial = t.run({ settings = { alpha = 99 } })
	t.equal(partial.data.settings, { alpha = 99, beta = "two" })

	local untouched = t.run({})
	t.equal(untouched.data.settings, { alpha = 10, beta = "two" })
end)

t.property("partial settings merge preserves unspecified defaults and overrides specified keys", function(draw)
	local g = t.gen
	local override_alpha = draw(g.booleans())
	local override_beta = draw(g.booleans())
	local alpha = draw(g.integers({ min = -50, max = 50 }))
	local beta = draw(g.sampled_from({ "x", "y", "custom" }))
	local given = {}
	if override_alpha then
		given.alpha = alpha
	end
	if override_beta then
		given.beta = beta
	end
	local run = t.run({ settings = given })
	t.equal(run.data.settings, {
		alpha = override_alpha and alpha or 10,
		beta = override_beta and beta or "two",
	})
end, { cases = 40 })

t.case("decide.valid_p, find_model, files.normalize_remote, and pure time helpers cover edge cases", function()
	-- decide.valid_p
	t.equal(heiko.decide.valid_p(0), true)
	t.equal(heiko.decide.valid_p(0.5), true)
	t.equal(heiko.decide.valid_p(1), true)
	t.equal(heiko.decide.valid_p(0 / 0), false)
	t.equal(heiko.decide.valid_p(math.huge), false)
	t.equal(heiko.decide.valid_p(-math.huge), false)
	t.equal(heiko.decide.valid_p(-0.01), false)
	t.equal(heiko.decide.valid_p(1.01), false)
	t.equal(heiko.decide.valid_p("0.5"), false)

	-- heiko.find_model bidirectional family <-> tier matching
	local models = {
		{ id = "m-fast", tier = "fast" },
		{ id = "m-sol", family = "sol" },
		{ id = "m-deep", tier = "deep" },
	}
	t.equal(heiko.find_model(models, "luna").id, "m-fast")
	t.equal(heiko.find_model(models, "fast").id, "m-fast")
	t.equal(heiko.find_model(models, "balanced").id, "m-sol")
	t.equal(heiko.find_model(models, "sol").id, "m-sol")
	t.equal(heiko.find_model(models, "astra").id, "m-deep")
	t.equal(heiko.find_model(models, "m-deep").id, "m-deep")
	t.equal(heiko.find_model(models, "terra"), nil)
	t.equal(heiko.find_model(models, ""), nil)

	-- files.normalize_remote including IPv6
	t.equal(heiko.files.normalize_remote("https://[::1]:8080/acme/app.git"), "[::1]/acme/app")
	t.equal(heiko.files.normalize_remote("ssh://git@[::1]:22/acme/app.git"), "[::1]/acme/app")
	t.equal(heiko.files.normalize_remote("git@[::1]:acme/app.git"), "[::1]/acme/app")
	t.equal(heiko.files.normalize_remote("[::1]:acme/app.git"), "[::1]/acme/app")
	t.equal(heiko.files.normalize_remote("/srv/git/app.git"), "/srv/git/app")
	t.equal(heiko.files.normalize_remote("   "), nil)

	-- pure time helpers
	t.equal(heiko.time.parse_duration("90s"), 90)
	t.equal(heiko.time.parse_duration(" 15m "), 900)
	t.equal(heiko.time.parse_duration("2h"), 7200)
	t.equal(heiko.time.parse_duration("3d"), 259200)
	t.equal(heiko.time.parse_duration("0s"), nil)
	t.equal(heiko.time.parse_duration("999999999999999999999d"), nil)
	t.equal(heiko.time.valid_wake_name("recheck_1-a"), true)
	t.equal(heiko.time.valid_wake_name("1bad"), false)
	t.equal(heiko.time.valid_wake_name(string.rep("a", 41)), false)
	t.equal(heiko.time.check_horizon(1030, 1000, "09:00"), "That is 09:00: a minute from now is the soonest")
	t.equal(heiko.time.check_horizon(1060, 1000, "09:01"), nil)
	t.equal(heiko.time.check_horizon(1000 + heiko.time.FURTHEST + 1, 1000, "later"), "A year ahead is the furthest")
end)
