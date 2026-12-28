local fixtures = require("fixtures")
-- Model just the user's draft per workspace. Never derive a destination or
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
	t.equal(text, m.drafts[m.owner] or "", "draft for " .. m.owner)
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
	m.app:assert_route("Inbox { done: false, item: None }")
	ui.click_button(m.app, "New run")
	m.owner = owner
end

local function append(m, text)
	click(m.app, "composer-input")
	-- A center click can land inside a long draft, particularly on a
	-- phone. Move to the end before modeling an append. Byte length is
	-- an upper bound on the number of right presses even for Unicode.
	local before = m.drafts[m.owner] or ""
	for _ = 1, #before do m.app:key("right") end
	m.app:type(text)
	m.drafts[m.owner] = before .. text
end

local function send(m)
	click(m.app, "composer-submit")
	local starts = ui.events(m.app, "NewRun")
	t.equal(#starts, 1)
	t.equal(starts[1].owner, if m.owner == "personal" then "personal" else fixtures.scope(m.owner))
	t.equal(starts[1].prompt, m.drafts[m.owner])
	m.drafts[m.owner] = nil
end

local function start(app, phone)
	if phone then app:phone() else app:desktop() end
	app:open("new-run")
	return { app = app, owner = owners[1], phone = phone, drafts = {} }
end

for _, phone in ipairs({ false, true }) do
	t.screen((phone and "phone" or "desktop") .. " owner workflow sends only the selected draft", function(app)
		local m = start(app, phone)
		for _, owner in ipairs(owners) do
			if owner ~= m.owner then switch(m, owner) end
			check(m)
			append(m, "work for " .. owner)
			check(m)
		end
		for _, owner in ipairs(owners) do
			switch(m, owner)
			check(m)
			send(m)
			check(m)
		end
		switch(m, owners[1])
		check(m)
	end)
end

t.screen_machine("owner workflow keeps drafts isolated across navigation", {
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
			t.assume(m.drafts[m.owner] ~= nil)
			send(m)
		end,
		resize = function(m)
			m.phone = not m.phone
			if m.phone then m.app:phone() else m.app:desktop() end
		end,
	},
}, { cases = 12 })
