-- Property tests, state machines, and concurrent hook testing (ADR 0049,
-- ADR 0054), required by `heiko_test` so each harness module stays well
-- under the 64 KiB module source limit.

return function(heiko, test, deps)
	local same = deps.same
	local shown = deps.shown
	local deep_copy = deps.deep_copy

-- Property tests (ADR 0049): generators over hegel's engine. Every
-- choice is the engine's, asked of the case it offered through the host's
-- `hegel` tool; this only shapes what it gives.
local gen = {}
test.gen = gen

-- Raised by `assume` and a filter that gave up: the case is dropped.
local ASSUMED = setmetatable({}, {
	__tostring = function()
		return "assumed false"
	end,
})

local function hegel(args)
	if tools == nil or tools.hegel == nil then
		error("a draw happens only inside a property", 3)
	end
	local value = tools.hegel(args)
	if value == json.null then
		return nil
	end
	return value
end

local Gen = {}
Gen.__index = Gen

local function new(label, produce)
	return setmetatable({ label = label, produce = produce }, Gen)
end

-- Validates `opts` against `allowed` keys and rejects non-finite numbers
-- (NaN / infinity, which serialize as JSON null and silently turn into
-- unbounded defaults).
local function check_opts(what, opts, allowed)
	if opts == nil then
		return {}
	end
	if type(opts) ~= "table" then
		error(what .. ": options must be a table", 3)
	end
	for key, val in pairs(opts) do
		if not allowed[key] then
			error(what .. ": unknown option `" .. tostring(key) .. "`", 3)
		end
		if type(val) == "number" and (val ~= val or val == math.huge or val == -math.huge) then
			error(what .. ": option `" .. tostring(key) .. "` must be finite", 3)
		end
	end
	return opts
end

-- `g`'s value, drawn in a span labelled with its kind: the engine
-- shrinks it as one piece. Always closes the span even when `g.produce`
-- raises `ASSUMED` or an error, marking `ASSUMED` spans as discarded.
local function draw(g)
	if getmetatable(g) ~= Gen then
		error("draw takes a generator, from t.gen", 2)
	end
	hegel({ op = "span_start", label = g.label })
	local ok, value = pcall(g.produce, draw)
	if not ok then
		hegel({ op = "span_stop", discard = (value == ASSUMED) })
		error(value, 0)
	end
	hegel({ op = "span_stop" })
	return value
end

local BOUNDS_OPTS = { min = true, max = true }
local BOOLEAN_OPTS = { p = true }
local TEXT_OPTS = {
	min = true,
	max = true,
	codec = true,
	alphabet = true,
	min_codepoint = true,
	max_codepoint = true,
	categories = true,
	exclude_categories = true,
	include_characters = true,
	exclude_characters = true,
}
local REGEX_OPTS = { fullmatch = true }
local LIST_OPTS = { min = true, max = true, unique = true }
local PROP_OPTS = { cases = true, reproduce = true }

-- Whole numbers from `min` to `max`, both kept, a bound between two
-- rounded inward (as are `text`'s and `lists`' lengths); unbounded ends
-- stay within what a Luau number holds exactly.
function gen.integers(opts)
	opts = check_opts("integers", opts, BOUNDS_OPTS)
	return new("integers", function()
		return hegel({ op = "integer", min = opts.min, max = opts.max })
	end)
end

-- Numbers from `min` to `max`: never NaN nor infinite.
function gen.floats(opts)
	opts = check_opts("floats", opts, BOUNDS_OPTS)
	return new("floats", function()
		return hegel({ op = "float", min = opts.min, max = opts.max })
	end)
end

-- `true` with probability `p` (one half).
function gen.booleans(opts)
	opts = check_opts("booleans", opts, BOOLEAN_OPTS)
	local p = opts.p ~= nil and opts.p or 0.5
	return new("booleans", function()
		return hegel({ op = "boolean", p = p })
	end)
end

-- Text of `min` to `max` characters, from `codec` ("ascii", "latin-1"
-- or Unicode, the default), `alphabet`, codepoint bounds, categories,
-- or explicit character include/exclude sets.
function gen.text(opts)
	opts = check_opts("text", opts, TEXT_OPTS)
	if opts.alphabet ~= nil and opts.categories ~= nil then
		error("text: cannot pass both `alphabet` and `categories`", 2)
	end
	local categories = opts.categories and array(opts.categories) or nil
	local exclude_categories = opts.exclude_categories and array(opts.exclude_categories) or nil
	return new("text", function()
		return hegel({
			op = "text",
			min = opts.min,
			max = opts.max,
			codec = opts.codec,
			alphabet = opts.alphabet,
			min_codepoint = opts.min_codepoint,
			max_codepoint = opts.max_codepoint,
			categories = categories,
			exclude_categories = exclude_categories,
			include_characters = opts.include_characters,
			exclude_characters = opts.exclude_characters,
		})
	end)
end

-- Text matching `pattern`, in Python's `re` syntax (fullmatch by default).
function gen.from_regex(pattern, opts)
	opts = check_opts("from_regex", opts, REGEX_OPTS)
	return new("from_regex", function()
		return hegel({ op = "regex", pattern = pattern, fullmatch = opts.fullmatch })
	end)
end

function gen.just(value)
	return new("just", function()
		return value
	end)
end

-- One of `values`, the first ones first as it shrinks.
function gen.sampled_from(values)
	if #values == 0 then
		error("sampled_from needs a value", 2)
	end
	return new("sampled_from", function()
		return values[hegel({ op = "integer", min = 1, max = #values })]
	end)
end

-- A value of one of `gens`.
function gen.one_of(gens)
	if #gens == 0 then
		error("one_of needs a generator", 2)
	end
	return new("one_of", function(d)
		return d(gens[hegel({ op = "integer", min = 1, max = #gens })])
	end)
end

-- `g`'s value, or nil.
function gen.optional(g)
	return new("optional", function(d)
		if hegel({ op = "boolean", p = 0.5 }) then
			return d(g)
		end
		return nil
	end)
end

-- A list of `element`s, `min` to `max` of them, none twice when
-- `unique`. The engine says, one element at a time, whether there is
-- another, so shrinking takes elements out.
function gen.lists(element, opts)
	opts = check_opts("lists", opts, LIST_OPTS)
	return new("lists", function(d)
		local out, seen = array({}), {}
		local list = hegel({ op = "collection", min = opts.min, max = opts.max })
		while hegel({ op = "more", id = list }) do
			local value = d(element)
			local key = opts.unique and json.encode(value)
			if key and seen[key] then
				hegel({ op = "reject", id = list })
			else
				if key then
					seen[key] = true
				end
				table.insert(out, value)
			end
		end
		return out
	end)
end

-- A table from keys of `keys` to values of `values`, `min` to `max`
-- entries.
function gen.dicts(keys, values, opts)
	opts = check_opts("dicts", opts, BOUNDS_OPTS)
	return new("dicts", function(d)
		local out = {}
		local list = hegel({ op = "collection", min = opts.min, max = opts.max })
		while hegel({ op = "more", id = list }) do
			local key = d(keys)
			if key == nil then
				error("dicts: key generator drew nil", 2)
			end
			if out[key] ~= nil then
				hegel({ op = "reject", id = list })
			else
				out[key] = d(values)
			end
		end
		return out
	end)
end

-- A table with each field of `fields` drawn from its generator, in
-- sorted order: the same draws give the same record.
function gen.records(fields)
	local names = {}
	for name in pairs(fields) do
		table.insert(names, name)
	end
	table.sort(names)
	return new("records", function(d)
		local out = {}
		for _, name in ipairs(names) do
			out[name] = d(fields[name])
		end
		return out
	end)
end

-- A value `build(draw)` makes from other draws.
function gen.composite(build)
	return new("composite", build)
end

function Gen:map(f)
	return new("map", function(d)
		return f(d(self))
	end)
end

function Gen:flatmap(f)
	return new("flatmap", function(d)
		return d(f(d(self)))
	end)
end

-- `self`'s values that `keep` keeps: three tries, then the case is
-- dropped. Rejected attempts close their span with `discard = true` so
-- shrinking skips dead draws.
function Gen:filter(keep)
	return new("filter", function(d)
		for _ = 1, 3 do
			hegel({ op = "span_start", label = self.label })
			local ok, value = pcall(self.produce, d)
			if not ok then
				hegel({ op = "span_stop", discard = (value == ASSUMED) })
				error(value, 0)
			end
			local keep_ok, kept = pcall(keep, value)
			if not keep_ok then
				hegel({ op = "span_stop", discard = (kept == ASSUMED) })
				error(kept, 0)
			end
			if kept then
				hegel({ op = "span_stop", discard = false })
				return value
			end
			hegel({ op = "span_stop", discard = true })
		end
		error(ASSUMED, 0)
	end)
end

-- Drops the case unless `ok`: the engine looks elsewhere.
function test.assume(ok)
	if not ok then
		error(ASSUMED, 0)
	end
end

local notes = array({})

-- A line for the failure's report, after what it drew.
function test.note(text)
	table.insert(notes, tostring(text))
end

local function noted(value)
	if type(value) == "string" then
		return string.format("%q", value)
	end
	return shown(value)
end

local properties = array({})
local property_names = {}
local last_origin = nil

-- Extracts a stable failure origin (file:line or explicit tag) so libhegel
-- groups shrunk candidates together even when error text embeds drawn values.
local function capture_origin(why, fallback_tag)
	if type(why) == "string" then
		local codemode = string.match(why, "^(codemode:%d+):")
		if codemode then
			return codemode
		end
		local mod, line = string.match(why, "^module:([^:@]+)[^:]*:(%d+):")
		if mod and line then
			return "module:" .. mod .. ":" .. line
		end
	end
	if fallback_tag ~= nil then
		return fallback_tag
	end
	if type(debug) == "table" and type(debug.info) == "function" then
		for level = 2, 16 do
			local source, line = debug.info(level, "sl")
			if source == nil then
				break
			end
			if type(source) == "string" and string.find(source, "heiko_test", 1, true) == nil and line and line > 0 then
				return source .. ":" .. tostring(line)
			end
		end
	end
	return nil
end

-- A property: `check(draw)` holds for whatever it draws. `opts` may
-- give `cases` (100 unless said) and `reproduce`, a failure's blob to
-- replay.
function test.property(name, check, opts)
	local key = tostring(name)
	if property_names[key] then
		error("duplicate property `" .. key .. "` in the same test file", 2)
	end
	property_names[key] = true
	table.insert(properties, { name = key, check = check, opts = check_opts("property", opts, PROP_OPTS) })
end

-- A state machine: `init(draw)` gives the model, each of `rules` (a
-- function of the model and `draw`, or `{ weight, run }`) changes it,
-- and `invariant(model)` holds after every step. `steps` is the most a
-- case takes (50).
function test.machine(name, spec, opts)
	local names = array({})
	for rule in pairs(spec.rules) do
		table.insert(names, rule)
	end
	table.sort(names)
	local weights = array({})
	local runs = {}
	for _, rule in ipairs(names) do
		local entry = spec.rules[rule]
		if type(entry) == "function" then
			entry = { run = entry }
		end
		table.insert(weights, entry.weight or 1)
		runs[rule] = entry.run
	end
	test.property(name, function(d)
		local model = spec.init and spec.init(d) or {}
		if spec.invariant then
			spec.invariant(model)
		end
		local machine = hegel({ op = "machine", rules = names, weights = weights, steps = spec.steps or 50 })
		local step = 0
		while hegel({ op = "round", id = machine }) do
			while true do
				local at = hegel({ op = "rule", id = machine })
				if at == nil then
					break
				end
				step += 1
				local before_notes = #notes
				test.note("step " .. step .. ": " .. names[at])
				local ok, why = pcall(runs[names[at]], model, d)
				if not ok and why == ASSUMED then
					while #notes > before_notes do
						table.remove(notes)
					end
					step -= 1
					hegel({ op = "rejected", id = machine })
				elseif not ok then
					if last_origin == nil then
						last_origin = capture_origin(why, "machine:rule:" .. names[at])
					end
					error(why, 0)
				elseif spec.invariant then
					spec.invariant(model)
				end
			end
		end
	end, opts)
	properties[#properties].machine = true
end

-- `value` as Luau source: keys sorted, so the same value reads the same.
local function literal(value)
	if type(value) == "string" then
		return string.format("%q", value)
	elseif type(value) ~= "table" then
		return tostring(value)
	end
	local keys = {}
	for key in pairs(value) do
		table.insert(keys, key)
	end
	table.sort(keys, function(a, b)
		return tostring(a) < tostring(b)
	end)
	local parts = {}
	local n = #value
	for i = 1, n do
		table.insert(parts, literal(value[i]))
	end
	for _, key in ipairs(keys) do
		if type(key) ~= "number" or key < 1 or key > n or key % 1 ~= 0 then
			local name = type(key) == "string" and string.match(key, "^[%a_][%w_]*$") and key
				or "[" .. literal(key) .. "]"
			table.insert(parts, name .. " = " .. literal(value[key]))
		end
	end
	return "{ " .. table.concat(parts, ", ") .. " }"
end

-- A machine of `heiko.machine` (ADR 0054), tested on hegel's engine: one
-- rule per event, firing in every state, its data drawn from
-- `spec.events[name]`. After each step: no error, the state in shape,
-- an event with no arm changing nothing, effects well formed, the step
-- the same when taken again, and the state the same through JSON. A
-- plugin adds `spec.init(draw)` (its model), `spec.event(model, event,
-- state, effects)` (the model told each event) and `spec.invariant(state,
-- model, effects)`; `spec.weights` by event, and `spec.steps`. A failure
-- notes its events as a `t.case` to paste, stepping `spec.as` (the
-- machine's name in the plugin's code, `machine` unless said).
--
-- A case starts from `machine.initial`, or with `spec.states` (a
-- generator of each state's fields, by state) from any of them too, in
-- shape, as records an older version kept hand one back; `spec.init`
-- gets the start state after `draw`. Once every case held, each arm (an
-- event from a state) some case took, or the property fails naming
-- those none took; `spec.untaken` lists the ones that may stay so, as
-- "event from state".
function test.machine_of(name, machine, spec, opts)
	spec = spec or {}
	local generators = spec.events or {}
	local function fails(m, why, tag)
		local lines = {
			"t.case(" .. string.format("%q", tostring(name) .. ": found") .. ", function()",
			"\tlocal state" .. (same(m.start, machine.initial) and "" or " = " .. literal(m.start)),
			"\tfor _, event in ipairs(" .. literal(m.events) .. ") do",
			"\t\tstate = " .. (spec.as or "machine") .. ":step(state, event)",
			"\tend",
			"\t-- " .. string.gsub(tostring(why), "\n", " "),
			"end)",
		}
		test.note("the case, to keep:\n" .. table.concat(lines, "\n"))
		if last_origin == nil then
			last_origin = capture_origin(why, tag and ("machine_of:" .. tag) or "machine_of")
		end
		error(why, 0)
	end
	local function check(m, ok, why, tag)
		if not ok then
			fails(m, why, tag)
		end
	end
	-- The arms the cases took, as "event from state".
	local taken = {}
	local rules = {}
	for _, event in ipairs(machine:events()) do
		rules[event] = {
			weight = spec.weights and spec.weights[event] or 1,
			run = function(m, draw)
				local e = {}
				if generators[event] ~= nil then
					for key, value in pairs(draw(generators[event])) do
						e[key] = value
					end
				end
				e.event = event
				table.insert(m.events, deep_copy(e))
				-- Each step starts from the state read back from JSON, as a
				-- hook's does on the host.
				local before = json.decode(json.encode(m.state))
				local handled = machine:handles(before, event)
				if handled then
					taken[event .. " from " .. before[machine.tag]] = true
				end
				local ok, next, effects = pcall(machine.step, machine, deep_copy(before), deep_copy(e))
				check(m, ok, "the step raised: " .. tostring(next), "step_raised:" .. event)
				if not handled then
					check(m, same(next, before), "`" .. event .. "` has no arm from `" .. before[machine.tag] .. "` and changed the state", "unhandled_state:" .. event)
					check(m, #effects == 0, "`" .. event .. "` has no arm from `" .. before[machine.tag] .. "` and gave effects", "unhandled_effects:" .. event)
				end
				local again, again_effects = machine:step(deep_copy(before), deep_copy(e))
				check(m, same(again, next) and same(again_effects, effects), "`" .. event .. "` from `" .. before[machine.tag] .. "` gave another answer when taken again", "nondeterministic:" .. event)
				check(m, same(json.decode(json.encode(next)), next), "the state does not read back the same from JSON: " .. shown(next), "json_roundtrip:" .. event)
				m.state = next
				m.effects = effects
				if spec.event then
					local fine, why = pcall(spec.event, m.model, e, next, effects)
					check(m, fine, why, "event_hook:" .. event)
				end
			end,
		}
	end
	-- Where a case may start: the initial state, or any of `spec.states`.
	local starts = array({ "initial" })
	for state in pairs(spec.states or {}) do
		assert(machine.fields[state] ~= nil, "spec.states names no state " .. tostring(state))
		table.insert(starts, state)
	end
	table.sort(starts)
	local function start(d)
		local from = #starts == 1 and "initial" or d(gen.sampled_from(starts))
		if from == "initial" then
			return deep_copy(machine.initial)
		end
		local state = {}
		for key, value in pairs(d(spec.states[from])) do
			state[key] = value
		end
		state[machine.tag] = from
		local ok, why = machine:shape(state)
		assert(ok, "spec.states." .. from .. " drew a state out of shape: " .. tostring(why))
		return state
	end
	test.machine(name, {
		init = function(d)
			local state = start(d)
			return {
				state = state,
				model = spec.init and spec.init(d, deep_copy(state)) or {},
				effects = {},
				events = array({}),
				-- The start, so a case to paste begins there.
				start = deep_copy(state),
			}
		end,
		rules = rules,
		invariant = function(m)
			local ok, why = machine:shape(m.state)
			check(m, ok, "the state " .. tostring(why), "shape")
			if spec.invariant then
				local fine, broke = pcall(spec.invariant, m.state, m.model, m.effects)
				check(m, fine, broke, "invariant")
			end
		end,
		steps = spec.steps,
	}, opts)
	properties[#properties].after = function()
		local may = {}
		for _, arm in ipairs(spec.untaken or {}) do
			may[arm] = true
		end
		local untaken = {}
		for event, arms in pairs(machine.on) do
			for from in pairs(arms) do
				local arm = event .. " from " .. from
				if not taken[arm] and not may[arm] then
					table.insert(untaken, "`" .. event .. "` from `" .. from .. "`")
				end
			end
		end
		table.sort(untaken)
		if #untaken > 0 then
			error("no case took " .. table.concat(untaken, ", ") .. "; draw the states they start from with spec.states, or list them in spec.untaken", 0)
		end
	end
end

-- A plugin through its ways in (ADR 0054), on hegel's engine. Each of
-- `spec.hooks` (a function of the fake run, `draw` and the world, or `{
-- weight, run }`) is a rule that starts that way in: a hook, an action, a
-- job's tick.
-- What it waits on pauses it: each function of `spec.run`'s `decide`,
-- `tools`, `http` and `infer`, called from a hook, waits until the rule
-- `answer` calls it, with `draw` after its arguments, or `fail` fails
-- it. So ways in can be under way at once, as on the host (ADR 0056):
-- each takes its steps in turn, and between two of one's steps, while it
-- awaits, any other may take its own, with the one model and the store.
-- A hook that raises fails the test, unless `spec.may_fail(hook, why)`.
-- `spec.invariant(world)` holds after each step: `world.run` (the fake
-- run, its stores, files and state), `world.under_way` (the ways in
-- waiting, each `{ hook, kind }`) and `world.failed`.
function test.hooks(name, spec, opts)
	local WAIT = {}
	local function waiting(kind, answer)
		return function(...)
			if not coroutine.isyieldable() then
				return answer(...)
			end
			local given = coroutine.yield(WAIT, { kind = kind, args = table.pack(...), answer = answer })
			if not given.ok then
				error(given.why, 0)
			end
			return table.unpack(given.values, 1, given.values.n)
		end
	end
	local function paused(set, kind)
		if type(set) ~= "table" then
			return set
		end
		local out = {}
		for key, f in pairs(set) do
			out[key] = type(f) == "function" and waiting(kind .. "." .. key, f) or f
		end
		return out
	end
	-- Runs `way` on until it waits or ends, with the reaches it had.
	local function go_on(world, way, ...)
		local args = table.pack(...)
		while true do
			world.run:_in_job(way.in_job)
			local results = table.pack(coroutine.resume(way.co, table.unpack(args, 1, args.n)))
			way.in_job = world.run:_in_job()
			world.run:_in_job(false)
			if coroutine.status(way.co) ~= "dead" then
				if results[2] == WAIT then
					local out = results[3]
					way.wait = out
					table.insert(world.under_way, way)
					test.note("  " .. way.hook .. " waits on " .. out.kind)
					return
				end
				-- Relay host-op yields (e.g. tools.hegel, tools.search) up to
				-- the enclosing codemode coroutine scheduler.
				args = table.pack(coroutine.yield(table.unpack(results, 2, results.n)))
			else
				local ok, out = results[1], results[2]
				if ok then
					return
				end
				if out == ASSUMED then
					error(ASSUMED, 0)
				end
				if spec.may_fail and spec.may_fail(way.hook, out) then
					table.insert(world.failed, { hook = way.hook, why = tostring(out) })
					return
				end
				if last_origin == nil then
					last_origin = capture_origin(out, "hooks:" .. way.hook)
				end
				error(way.hook .. " raised: " .. tostring(out), 0)
			end
		end
	end
	local rules = {}
	for hook, entry in pairs(spec.hooks or {}) do
		if hook == "answer" or hook == "fail" then
			error("t.hooks: hook name `" .. hook .. "` is reserved", 2)
		end
		if type(entry) == "function" then
			entry = { run = entry }
		end
		rules[hook] = {
			weight = entry.weight or 1,
			run = function(world, draw)
				local way = {
					hook = hook,
					in_job = false,
					co = coroutine.create(function()
						return entry.run(world.run, draw, world)
					end),
				}
				go_on(world, way)
			end,
		}
	end
	local function take(world, draw)
		test.assume(#world.under_way > 0)
		local at = draw(gen.integers({ min = 1, max = #world.under_way }))
		return table.remove(world.under_way, at)
	end
	rules.answer = {
		weight = 2,
		run = function(world, draw)
			local way = take(world, draw)
			local args = way.wait.args
			local ok, values = pcall(function()
				return table.pack(way.wait.answer(table.unpack(args, 1, args.n), draw))
			end)
			test.note("  " .. way.hook .. " gets its " .. way.wait.kind .. (ok and "" or ", which fails"))
			go_on(world, way, { ok = ok, values = values, why = values })
		end,
	}
	rules.fail = {
		weight = 0.5,
		run = function(world, draw)
			local way = take(world, draw)
			test.note("  " .. way.hook .. "'s " .. way.wait.kind .. " fails")
			go_on(world, way, { ok = false, why = "the " .. way.wait.kind .. " failed (t.hooks)" })
		end,
	}
	test.machine(name, {
		init = function()
			local given = table.clone(spec.run or {})
			given.decide = paused(given.decide, "decide")
			given.tools = paused(given.tools, "tool")
			given.chats = paused(given.chats, "chats")
			if type(given.allow) == "function" then
				given.allow = waiting("allow", given.allow)
			end
			if type(given.http) == "function" then
				given.http = waiting("http", given.http)
			end
			if type(given.infer) == "function" then
				given.infer = waiting("infer", given.infer)
			end
			return { run = test.run(given), under_way = array({}), failed = array({}) }
		end,
		rules = rules,
		invariant = spec.invariant,
		steps = spec.steps,
	}, opts)
end

-- The file's properties, for the host to run one at a time.
function heiko._mark_last_property_screen()
	if #properties > 0 then
		properties[#properties].screen = true
	end
end

function heiko._properties()
	local out = array({})
	for _, p in ipairs(properties) do
		table.insert(out, {
			name = p.name,
			cases = p.opts.cases or json.null,
			reproduce = p.opts.reproduce or json.null,
			machine = p.machine == true,
			screen = p.screen == true,
		})
	end
	return out
end

-- One case of the property `name`, on the case the host holds: how it
-- ended, for the host to tell the engine.
local function run_case(name)
	local property
	for _, p in ipairs(properties) do
		if p.name == name then
			property = p
		end
	end
	if property == nil then
		return { status = "interesting", error = "no property " .. name, notes = notes }
	end
	local at = 0
	local function top(g)
		local value = draw(g)
		at += 1
		table.insert(notes, "draw " .. at .. " = " .. noted(value))
		return value
	end
	local ok, why = xpcall(function()
		return property.check(top)
	end, function(err)
		if err ~= ASSUMED and last_origin == nil then
			last_origin = capture_origin(err, nil)
		end
		return err
	end)
	if ok then
		return { status = "valid" }
	end
	if why == ASSUMED then
		return { status = "invalid" }
	end
	return { status = "interesting", error = tostring(why), origin = last_origin, notes = notes }
end

-- Every case the engine offers of the property `name`, one after
-- another in this VM: what a case changes of the file's own values, the
-- next one sees.
function heiko._run_cases(name)
	local held = true
	while hegel({ op = "next" }) do
		table.clear(notes)
		last_origin = nil
		local outcome = run_case(name)
		held = held and outcome.status ~= "interesting"
		hegel({
			op = "end",
			status = outcome.status,
			error = outcome.error,
			origin = outcome.origin,
			notes = outcome.notes,
		})
	end
	-- What a property checks of all its cases, once each held.
	for _, p in ipairs(properties) do
		if p.name == name and held and p.after and not p.opts.reproduce then
			p.after()
		end
	end
	return { done = true }
end

end
