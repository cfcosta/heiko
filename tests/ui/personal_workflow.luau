-- Model just the user's one personal draft. Never derive a destination or
-- expected prompt from the UI under test.
local t = require("heiko").test
local ui = require("ui")
local click_search_result = ui.click_search_result
local g = t.gen
local owners = { "personal", "docbert", "homelab" }

local click = ui.click

local function check(m)
	m.app:assert_route("NewRun")
	m.app:assert_layout_clean()
	m.app:assert_hittable("composer-input")
	local text = nil
	for _, element in ipairs(m.app:elements()) do
		if element.id == "composer-input" then text = element.text end
	end
	t.equal(text, m.draft or "", "personal draft after visiting " .. m.owner)
	for _, event in ipairs(m.app:take_events()) do
		if type(event) == "table" and event.NewRun then
			error("unexpected launch in " .. m.owner)
		end
	end
end

local function switch(m, owner)
	local label = if owner == "personal" then "Personal" else owner
	if m.phone then
		ui.click_button(m.app, "Search")
		m.app:type(label)
		click_search_result(m.app, label)
	else
		ui.click_button(m.app, label)
	end
	if owner ~= "personal" then
		m.app:assert_route("Home")
		if not m.phone then
			ui.click_button(m.app, "Personal")
		end
		ui.click_button(m.app, "New run")
	end
	t.equal(m.app:active_owner(), "personal")
	m.owner = owner
end

local function append(m, text)
	click(m.app, "composer-input")
	-- A center click can land inside a long draft, particularly on a
	-- phone. Move to the end before modeling an append. Byte length is
	-- an upper bound on the number of right presses even for Unicode.
	local before = m.draft or ""
	for _ = 1, #before do m.app:key("right") end
	m.app:type(text)
	m.draft = before .. text
end

local function send(m)
	click(m.app, "composer-submit")
	local starts = ui.events(m.app, "NewRun")
	t.equal(#starts, 1)
	t.equal(starts[1].owner, nil, "a personal request cannot supply an agent identity")
	t.equal(starts[1].prompt, m.draft)
	m.draft = nil
end

local function start(app, phone)
	if phone then app:phone() else app:desktop() end
	app:open("new-run")
	return { app = app, owner = owners[1], phone = phone }
end

for _, phone in ipairs({ false, true }) do
	t.screen((phone and "phone" or "desktop") .. " personal draft survives visits to other trackers", function(app)
		local m = start(app, phone)
		for _, owner in ipairs(owners) do
			if owner ~= m.owner then switch(m, owner) end
			check(m)
			append(m, "work for " .. owner)
			check(m)
		end
		send(m)
		check(m)
		switch(m, owners[1])
		check(m)
	end)
end

t.screen_machine("personal composer keeps its one draft across navigation", {
	init = function(draw, app)
		return start(app, draw(g.booleans()))
	end,
	steps = 10,
	invariant = check,
	rules = {
		type = function(m, draw)
			append(m, draw(g.sampled_from({ "abc", "42", "café" })))
		end,
		switch = function(m, draw)
			local owner = draw(g.sampled_from(owners))
			t.assume(owner ~= m.owner)
			switch(m, owner)
		end,
		send = function(m)
			t.assume(m.draft ~= nil)
			send(m)
		end,
		resize = function(m)
			m.phone = not m.phone
			if m.phone then m.app:phone() else m.app:desktop() end
		end,
	},
}, { cases = 12 })
