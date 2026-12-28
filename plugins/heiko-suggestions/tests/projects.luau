-- Suggestions are a workspace's: what a run in one workspace ends with is
-- asked, kept, shown, taken and dismissed there, and never in another,
-- whatever repository of the workspace the run works in.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen

-- Ids where one starts with another, so a prefix is not mistaken for a
-- owner.
local OWNERS = { "alpha", "alpha-2", "beta" }
local REPOS = {
	alpha = { "core" },
	["alpha-2"] = { "core", "docs" },
	beta = { "api", "web", "infra" },
}

local function tag(owner, n)
	return "tag:" .. owner .. ":" .. n
end

-- The workspace a text was made in, by its tag.
local function tagged(text)
	return string.match(text, "tag:([%w%-]+):%d+")
end

-- A world of owners that share the host's stores, one database a
-- owner.
local function world()
	local stores = {}
	for _, owner in ipairs(OWNERS) do
		stores[owner] = {}
	end
	-- `ended`: how many runs ended in each; `waiting` and `answered`: the
	-- run each one's request, and its last answer, is about.
	return { stores = stores, ended = {}, waiting = {}, answered = {}, asked = 0 }
end

-- A run of `owner` whose home is its repository number `home`, that
-- last asked for `n`. The model answers with the tag of what it was
-- asked about.
local function run_in(w, owner, home, n)
	return t.run({
		owner = owner,
		checkout = { name = REPOS[owner][home] },
		stores = w.stores,
		store = w.stores[owner],
		models = { { id = "gpt-6-luna", family = "luna" } },
		transcript = array({
			{ role = "user", text = "work on " .. tag(owner, n or 0) },
			{ role = "assistant", text = "Done." },
		}),
		infer = function(args)
			w.asked += 1
			local about = string.match(args.task, "<ask>\nwork on (tag:[%w%-]+:%d+)")
			return {
				ok = true,
				value = {
					suggestions = {
						{ title = "First " .. about .. " " .. w.asked, prompt = "Do the first of " .. about .. " " .. w.asked, why = "w" },
						{ title = "Then " .. about .. " " .. w.asked, prompt = "Do the next of " .. about .. " " .. w.asked, why = "w" },
					},
				},
			}
		end,
	})
end

-- Every other workspace's store, as it is now.
local function others(w, owner)
	local out = {}
	for _, other in ipairs(OWNERS) do
		if other ~= owner then
			out[other] = json.decode(json.encode({ kept = w.stores[other] }))
		end
	end
	return out
end

-- What `owner` shows holds nothing made in another.
local function own_only(w, owner)
	local r = run_in(w, owner, 1)
	for _, s in ipairs(w.stores[owner].suggestions or {}) do
		t.equal(tagged(s.title), owner, "a suggestion kept in " .. owner)
		t.equal(tagged(s.prompt), owner)
	end
	local request = w.stores[owner].request
	if request ~= nil then
		t.equal(tagged(request.digest.asks[1]), owner, "the request kept in " .. owner)
	end
	local data = r:owner_data()
	if data.composer ~= nil then
		t.equal(tagged(data.composer.placeholder), owner, "the composer of " .. owner)
	end
	local shown = 0
	for of in string.gmatch(json.encode(r:page("suggested", {})), "tag:([%w%-]+):%d+") do
		t.equal(of, owner, "the page of " .. owner)
		shown += 1
	end
	if data.composer ~= nil then
		t.equal(shown > 0, true, "the page of " .. owner .. " lists what the composer says")
	end
	if not w.ended[owner] then
		t.equal(w.stores[owner], {}, owner .. " had no run")
		t.equal(data.composer, nil)
	end
end

local function a_owner(draw)
	local owner = draw(g.sampled_from(OWNERS))
	return owner, draw(g.integers({ min = 1, max = #REPOS[owner] }))
end

-- A pending suggestion of `owner`, if it has one.
local function a_pending(w, owner, draw)
	local pending = {}
	for _, s in ipairs(w.stores[owner].suggestions or {}) do
		if s.status == "pending" then
			table.insert(pending, s)
		end
	end
	t.assume(#pending > 0)
	return draw(g.sampled_from(pending))
end

t.machine("what a workspace is suggested never shows in another", {
	init = world,
	rules = {
		run_ends = function(w, draw)
			local owner, home = a_owner(draw)
			local before = others(w, owner)
			w.ended[owner] = (w.ended[owner] or 0) + 1
			w.waiting[owner] = w.ended[owner]
			run_in(w, owner, home, w.ended[owner]):run_end({ stop = "Stop", text = "done" })
			t.equal(w.stores[owner].request.digest.asks, { "work on " .. tag(owner, w.ended[owner]) })
			t.equal(others(w, owner), before)
		end,
		tick = function(w, draw)
			local owner, home = a_owner(draw)
			run_in(w, owner, home):job("suggest")
			for _, each in ipairs(OWNERS) do
				t.equal(w.stores[each].request, nil)
				if w.waiting[each] then
					local newest = run_in(w, each, 1):owner_data().composer
					t.contains(newest.placeholder, tag(each, w.waiting[each]), "the newest of " .. each)
					w.answered[each], w.waiting[each] = w.waiting[each], nil
				end
			end
		end,
		starts_with = function(w, draw)
			-- A run of one workspace starts with a prompt suggested in any.
			local from = draw(g.sampled_from(OWNERS))
			local s = a_pending(w, from, draw)
			local owner, home = a_owner(draw)
			local before = others(w, owner)
			run_in(w, owner, home):start({ input = s.prompt })
			t.equal(others(w, owner), before)
		end,
		dismisses = function(w, draw)
			-- With the id of a suggestion of any owner: ids are a
			-- owner's own, so another's may name one here or none.
			local from = draw(g.sampled_from(OWNERS))
			local s = a_pending(w, from, draw)
			local owner, home = a_owner(draw)
			local before = others(w, owner)
			local ok = pcall(function()
				run_in(w, owner, home):action("dismiss", { id = s.id })
			end)
			if from == owner then
				t.equal(ok, true)
			end
			t.equal(others(w, owner), before)
		end,
		asks_again = function(w, draw)
			local owner, home = a_owner(draw)
			local before = others(w, owner)
			local ok = pcall(function()
				run_in(w, owner, home):action("again", {})
			end)
			t.equal(ok, w.answered[owner] ~= nil)
			if ok then
				-- The request is the last answered run's again.
				w.waiting[owner] = w.answered[owner]
			end
			t.equal(others(w, owner), before)
		end,
	},
	invariant = function(w)
		for _, owner in ipairs(OWNERS) do
			own_only(w, owner)
		end
	end,
})

local function seed(owner, home, tick_owner, tick_home)
	local w = world()
	run_in(w, owner, home, 1):run_end({ stop = "Stop", text = "done" })
	run_in(w, tick_owner or owner, tick_home or 1):job("suggest")
	return w
end

t.case("a run that ends in one workspace suggests nothing in another", function()
	local w = seed("alpha", 1, "beta", 2)
	t.contains(run_in(w, "alpha", 1):owner_data().composer.placeholder, "tag:alpha:1")
	t.equal(run_in(w, "alpha-2", 2):owner_data(), {})
	t.equal(run_in(w, "beta", 3):owner_data(), {})
	t.equal(w.stores["alpha-2"], {})
	t.equal(w.stores.beta, {})
end)

t.case("a workspace's suggestions are the same from each of its repositories", function()
	local w = seed("beta", 2)
	local from_api = run_in(w, "beta", 1):owner_data()
	t.equal(run_in(w, "beta", 3):owner_data(), from_api)
	t.contains(from_api.composer.placeholder, "tag:beta:1")
end)

t.case("a prompt suggested in one workspace is not taken by a run of another", function()
	local w = seed("alpha", 1)
	local prompt = w.stores.alpha.suggestions[1].prompt
	run_in(w, "alpha-2", 1):start({ input = prompt })
	t.equal(w.stores.alpha.suggestions[1].status, "pending")
	t.equal(w.stores["alpha-2"], {})
	run_in(w, "alpha", 1):start({ input = prompt })
	t.equal(w.stores.alpha.suggestions[1].status, "taken")
end)

t.case("the page offers each prompt from the selected workspace once", function()
	local w = seed("beta", 1)
	local buttons = t.ui.find(run_in(w, "beta", 2):page("suggested", {}), "button", function(node)
		return node.action == "heiko.composer"
	end)
	local prompts = {}
	for _, suggestion in w.stores.beta.suggestions do
		t.equal(suggestion.status, "pending")
		prompts[suggestion.prompt] = true
	end
	t.equal(#buttons, 2)
	for _, button in buttons do
		t.equal(prompts[button.args.text], true)
		prompts[button.args.text] = nil
	end
	t.equal(prompts, {})
end)
