local t = require("heiko").test

local function composer(app)
	for _, el in ipairs(app:elements()) do
		if el.id == "composer-input" then return el.text end
	end
	error("missing composer")
end

local function write(app, text)
	app:click("composer-input")
	for _ = 1, #composer(app) do app:key("right") end
	app:type(text)
end

local function submit(app, text, project)
	app:take_events()
	app:click("composer-save-later")
	local events = app:take_events()
	t.equal(#events, 1)
	local save = events[1].PluginAct
	t.equal(save.plugin, "heiko-luau-plugins")
	t.equal(save.action.plugin, "heiko-issues")
	t.equal(save.action.project, project)
	t.equal(save.action.action, "save")
	t.equal(save.action.args.text, string.match(text, "^%s*(.-)%s*$"))
	t.equal(type(save.request), "string")
	return save
end

local function finish(app, save, failure)
	app:host_update({ PluginActionFinished = {
		plugin = save.plugin, request = save.request, error = failure,
	} })
end

for _, screen in ipairs({ "new", "new-run" }) do
	t.screen("#162 " .. screen .. " preserves a rejected save and retries once", function(app)
		app:desktop()
		app:open(screen)
		app:take_events()
		app:click("composer-save-later")
		t.equal(#app:take_events(), 0)
		write(app, "   ")
		app:take_events()
		app:click("composer-save-later")
		t.equal(#app:take_events(), 0)
		write(app, "Collect invoice figures")
		local draft = composer(app)
		local save = submit(app, draft, "heiko-agent")
		t.equal(composer(app), draft)
		t.equal(pcall(function() app:assert_hittable("composer-save-later") end), false)
		finish(app, { plugin = "other", request = save.request }, "peer failure")
		app:assert_text("Saving")
		finish(app, save, "Issue storage offline")
		app:click("nav-inbox")
		app:click("nav-new-run")
		app:assert_text("Issue storage offline")
		t.equal(composer(app), draft)
		local retry = submit(app, draft, "heiko-agent")
		t.equal(save.request == retry.request, false)
		finish(app, save)
		t.equal(composer(app), draft)
		finish(app, retry)
		t.equal(composer(app), "")
		finish(app, retry, "late reply")
		t.equal(composer(app), "")
	end)
end

t.screen("#162 success in another project clears only the original draft", function(app)
	app:desktop()
	app:open("new-run")
	write(app, "Collect invoice figures")
	local save = submit(app, composer(app), "heiko-agent")
	app:click("project-docbert")
	app:click("nav-new-run")
	write(app, "Docbert's draft")
	finish(app, save)
	t.equal(composer(app), "Docbert's draft")
	app:click("project-heiko-agent")
	app:click("nav-new-run")
	t.equal(composer(app), "")
end)

t.screen("#162 recovery keeps subsequent edits", function(app)
	app:desktop()
	app:open("new-run")
	write(app, "Collect invoice figures")
	local save = submit(app, composer(app), "heiko-agent")
	write(app, " tomorrow")
	finish(app, save, "Issue storage offline")
	t.equal(composer(app), "Collect invoice figures tomorrow")
	app:assert_hittable("composer-save-restore")
	local retry = submit(app, "Collect invoice figures", "heiko-agent")
	finish(app, retry)
	t.equal(composer(app), "Collect invoice figures tomorrow")
end)

t.screen_machine("#162 correlated saves preserve per-project drafts through generated histories", {
	init = function(_, app)
		app:desktop()
		app:open("new-run")
		return {
			app = app, project = "heiko-agent",
			drafts = { ["heiko-agent"] = { text = "", revision = 0 }, docbert = { text = "", revision = 0 } },
		}
	end,
	steps = 12,
	rules = {
		edit = function(m)
			local draft = m.drafts[m.project]
			write(m.app, "x")
			draft.text ..= "x"
			draft.revision += 1
		end,
		switch = function(m)
			m.project = m.project == "heiko-agent" and "docbert" or "heiko-agent"
			m.app:click("project-" .. m.project)
			m.app:click("nav-new-run")
		end,
		navigate = function(m)
			m.app:click("nav-inbox")
			m.app:click("nav-new-run")
		end,
		save = function(m)
			local draft = m.drafts[m.project]
			t.assume(draft.pending == nil)
			t.assume(draft.failed ~= nil or draft.text ~= "")
			if m.project == "docbert" then
				-- The fixture contributes the issue tracker only for Heiko.
				m.app:take_events()
				m.app:click("composer-save-later")
				t.equal(#m.app:take_events(), 0)
				return
			end
			local text = if draft.failed then draft.failed.text else draft.text
			local rev = if draft.failed then draft.failed.revision else draft.revision
			draft.pending = { save = submit(m.app, text, m.project), text = text, revision = rev }
			draft.failed = nil
			t.equal(pcall(function() m.app:assert_hittable("composer-save-later") end), false)
		end,
		reply = function(m, draw)
			local project = if draw(t.gen.booleans()) then "heiko-agent" else "docbert"
			local draft = m.drafts[project]
			t.assume(draft.pending ~= nil)
			local failure = if draw(t.gen.booleans()) then "Issue storage offline" else nil
			local pending = draft.pending
			finish(m.app, pending.save, failure)
			draft.last = pending.save
			draft.pending = nil
			if failure then
				draft.failed = pending
			elseif draft.revision == pending.revision then
				draft.text = ""
				draft.revision += 1
			end
		end,
		stale = function(m)
			local draft = m.drafts[m.project]
			t.assume(draft.last ~= nil)
			finish(m.app, draft.last)
		end,
	},
	invariant = function(m)
		t.equal(composer(m.app), m.drafts[m.project].text)
	end,
}, { cases = 12 })

t.screen("#162 saving without an issue contribution keeps the draft", function(app)
	app:desktop()
	app:open("new-run")
	app:seed_catalog({ projects = { { id = "heiko-agent" } } })
	app:click("nav-new-run")
	write(app, "Keep my work")
	app:take_events()
	app:click("composer-save-later")
	t.equal(#app:take_events(), 0)
	t.equal(composer(app), "Keep my work")
end)
