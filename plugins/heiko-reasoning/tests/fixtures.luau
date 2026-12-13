-- The states the demo shows, as the plugin leaves them, and the view it
-- draws from each.
local heiko = require("heiko")
local t = heiko.test
local h = require("test_helpers")

-- gpt-5.5's levels.
local EFFORTS = { "none", "low", "medium", "high", "xhigh" }

-- What the decider charges per million bytes of a request, as heiko's fake decider
-- counts them: one token a byte.
local PRICE_PER_MILLION_INPUT = 0.042

-- The request as Decider gets it: each question as `{ type, instructions,
-- criteria }`.
local function wire(request)
	local questions = {}
	for id, q in pairs(request.questions) do
		local criteria = q.levels
		if q.kind == "choice" then
			criteria = {}
			for name, description in pairs(q.options) do
				if type(name) == "number" then
					criteria[description] = json.null
				else
					criteria[name] = description
				end
			end
		elseif q.kind == "predicate" then
			criteria = (q.yes ~= nil or q.no ~= nil) and { ["true"] = q.yes, ["false"] = q.no } or nil
		end
		questions[id] = { type = q.kind, instructions = q.question, criteria = criteria }
	end
	return { state = request.state, questions = questions }
end

local function wire_cost(request)
	return #json.encode(wire(request)) * PRICE_PER_MILLION_INPUT / 1000000
end

local function demo_run(id, state, probs, confidence, task, prefix)
	local fake = h.decide(probs, confidence, { cost = wire_cost })
	local r = h.run({ id = id, state = state, decide = fake })
	r:start(h.starting({
		input = task,
		instructions = "You are a coding agent.",
		model = "gpt-5.5",
		efforts = EFFORTS,
		prefix = prefix,
	}))
	return r
end

-- High picked as the run starts.
t.fixture("chose", function()
	local r = demo_run("demo", {}, { 0.01, 0.02, 0.09, 0.84, 0.04 }, 0.84, "Fix the flaky retry test", 0)
	return { state = r.state, view = r:view() }
end)

-- A later message of a 48k-token conversation keeps medium over the decider's
-- high.
t.fixture("kept", function()
	local earlier = demo_run("earlier", {}, { 0.01, 0.03, 0.9, 0.05, 0.01 }, 0.9, "Design the retry pool", 0)
	h.finish(earlier, "Done.", 3)
	local r = demo_run("demo", earlier.state, { 0.01, 0.03, 0.11, 0.81, 0.04 }, 0.81, "Fix the flaky retry test", 48213)
	return { state = r.state, view = r:view() }
end)
