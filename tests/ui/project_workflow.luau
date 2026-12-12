-- Model just the user's draft per project. Never derive a destination or
-- expected prompt from the UI under test.
local t = require("heiko").test
local g = t.gen
local projects = { "heiko-agent", "docbert", "homelab" }

local function click(app, id)
	app:assert_hittable(id)
	app:click(id)
end

local function check(m)
	m.app:assert_route("NewRun")
	m.app:assert_layout_clean()
	m.app:assert_hittable("composer-input")
	local text = nil
	for _, element in ipairs(m.app:elements()) do
		if element.id == "composer-input" then text = element.text end
	end
	t.equal(text, m.drafts[m.project] or "", "draft for " .. m.project)
	for _, event in ipairs(m.app:take_events()) do
		if type(event) == "table" and event.NewRun then
			error("unexpected launch in " .. m.project)
		end
	end
end

local function switch(m, project)
	if m.phone then
		click(m.app, "btn-search")
		m.app:type(project)
		click(m.app, "search-project-" .. project)
	else
		click(m.app, "project-" .. project)
	end
	m.app:assert_route("Inbox { done: false, item: None }")
	click(m.app, m.phone and "phone-new-run-btn" or "nav-new-run")
	m.project = project
end

local function append(m, text)
	click(m.app, "composer-input")
	-- A center click can land inside a long draft, particularly on a
	-- phone. Move to the end before modeling an append. Byte length is
	-- an upper bound on the number of right presses even for Unicode.
	local before = m.drafts[m.project] or ""
	for _ = 1, #before do m.app:key("right") end
	m.app:type(text)
	m.drafts[m.project] = before .. text
end

local function send(m)
	click(m.app, "composer-submit")
	local starts = {}
	for _, event in ipairs(m.app:take_events()) do
		if type(event) == "table" and event.NewRun then table.insert(starts, event.NewRun) end
	end
	t.equal(#starts, 1)
	t.equal(starts[1].project, m.project)
	t.equal(starts[1].prompt, m.drafts[m.project])
	m.drafts[m.project] = nil
end

local function start(app, phone)
	if phone then app:phone() else app:desktop() end
	app:open("new-run")
	return { app = app, project = projects[1], phone = phone, drafts = {} }
end

for _, phone in ipairs({ false, true }) do
	t.screen((phone and "phone" or "desktop") .. " project workflow sends only the selected draft", function(app)
		local m = start(app, phone)
		for _, project in ipairs(projects) do
			if project ~= m.project then switch(m, project) end
			check(m)
			append(m, "work for " .. project)
			check(m)
		end
		for _, project in ipairs(projects) do
			switch(m, project)
			check(m)
			send(m)
			check(m)
		end
		switch(m, projects[1])
		check(m)
	end)
end

t.screen_machine("project workflow keeps drafts isolated across navigation", {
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
			local project = draw(g.sampled_from(projects))
			t.assume(project ~= m.project)
			switch(m, project)
		end,
		send = function(m)
			t.assume(m.drafts[m.project] ~= nil)
			send(m)
		end,
		resize = function(m)
			m.phone = not m.phone
			if m.phone then m.app:phone() else m.app:desktop() end
		end,
	},
}, { cases = 12 })
