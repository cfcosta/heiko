local fixtures = require("fixtures")
local t = require("heiko").test
local ui = require("ui")
local composer = ui.composer_text

local function write(app, text)
	app:click("composer-input")
	for _ = 1, #composer(app) do app:key("right") end
	app:type(text)
end

local function submit(app, text, owner)
	app:take_events()
	app:click("composer-save-later")
	local events = app:take_events()
	t.equal(#events, 1)
	local save = events[1].PluginAct
	t.equal(save.plugin, "heiko-luau-plugins")
	t.equal(save.action.plugin, "heiko-issues")
	t.equal(save.action.act, "page_action")
	t.equal(save.action.scope.owner, if owner == "personal" then "personal" else fixtures.scope(owner))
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
		local save = submit(app, draft, "personal")
		t.equal(composer(app), draft)
		t.equal(pcall(function() app:assert_hittable("composer-save-later") end), false)
		finish(app, { plugin = "other", request = save.request }, "peer failure")
		app:assert_text("Saving")
		finish(app, save, "Issue storage offline")
		app:click("Inbox")
		app:click("New run")
		app:assert_text("Issue storage offline")
		t.equal(composer(app), draft)
		local retry = submit(app, draft, "personal")
		t.equal(save.request == retry.request, false)
		finish(app, save)
		t.equal(composer(app), draft)
		finish(app, retry)
		t.equal(composer(app), "")
		finish(app, retry, "late reply")
		t.equal(composer(app), "")
	end)
end

t.screen("#162 a save that completes on a different tracker clears the matching personal draft", function(app)
	app:desktop()
	app:open("new-run")
	write(app, "Collect invoice figures")
	local save = submit(app, composer(app), "personal")
	app:click("docbert")
	t.equal(app:active_owner(), fixtures.scope("docbert"))
	finish(app, save)
	t.equal(app:active_owner(), fixtures.scope("docbert"))
	app:click("New run")
	t.equal(app:active_owner(), "personal")
	t.equal(composer(app), "")
end)

t.screen("#162 recovery keeps subsequent edits", function(app)
	app:desktop()
	app:open("new-run")
	write(app, "Collect invoice figures")
	local save = submit(app, composer(app), "personal")
	write(app, " tomorrow")
	finish(app, save, "Issue storage offline")
	t.equal(composer(app), "Collect invoice figures tomorrow")
	app:assert_hittable("composer-save-restore")
	local retry = submit(app, "Collect invoice figures", "personal")
	finish(app, retry)
	t.equal(composer(app), "Collect invoice figures tomorrow")
end)

t.screen("Restore appends the rejected submission as a separate paragraph once", function(app)
	app:desktop()
	app:open("new-run")
	write(app, "Original wording")
	local save = submit(app, composer(app), "personal")
	app:click("composer-input")
	app:key("mod+a")
	app:type("New thought")
	finish(app, save, "Issue storage offline")
	app:click("composer-save-restore")
	t.equal(composer(app), "New thought\n\nOriginal wording")
	t.equal(#ui.events(app, "PluginAct"), 0)
	finish(app, save)
	t.equal(composer(app), "New thought\n\nOriginal wording")
end)

t.screen_machine("#162 correlated saves preserve per-owner drafts through generated histories", {
	init = function(_, app)
		app:desktop()
		app:open("new-run")
		return {
			app = app, owner = "personal",
			drafts = { ["personal"] = { text = "", revision = 0 }, docbert = { text = "", revision = 0 } },
		}
	end,
	steps = 12,
	rules = {
		edit = function(m)
			local draft = m.drafts[m.owner]
			write(m.app, "x")
			draft.text ..= "x"
			draft.revision += 1
		end,
		switch = function(m)
			m.owner = m.owner == "personal" and "docbert" or "personal"
			m.app:click(if m.owner == "personal" then "Personal" else m.owner)
			m.app:click("New run")
		end,
		navigate = function(m)
			m.app:click("Inbox")
			m.app:click("New run")
		end,
		save = function(m)
			local draft = m.drafts[m.owner]
			t.assume(draft.pending == nil)
			t.assume(draft.failed ~= nil or draft.text ~= "")
			if m.owner == "docbert" then
				-- The fixture contributes the issue tracker only for Heiko.
				m.app:take_events()
				m.app:click("composer-save-later")
				t.equal(#m.app:take_events(), 0)
				return
			end
			local text = if draft.failed then draft.failed.text else draft.text
			local rev = if draft.failed then draft.failed.revision else draft.revision
			draft.pending = { save = submit(m.app, text, m.owner), text = text, revision = rev }
			draft.failed = nil
			t.equal(pcall(function() m.app:assert_hittable("composer-save-later") end), false)
		end,
		reply = function(m, draw)
			local owner = if draw(t.gen.booleans()) then "personal" else "docbert"
			local draft = m.drafts[owner]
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
			local draft = m.drafts[m.owner]
			t.assume(draft.last ~= nil)
			finish(m.app, draft.last)
		end,
	},
	invariant = function(m)
		t.equal(composer(m.app), m.drafts[m.owner].text)
	end,
}, { cases = 12 })

t.screen("#162 saving without an issue contribution keeps the draft", function(app)
	app:desktop()
	app:open("new-run")
	app:seed_catalog({ owners = fixtures.owners({ { id = "personal" } }) })
	app:click("New run")
	write(app, "Keep my work")
	app:take_events()
	app:click("composer-save-later")
	t.equal(#app:take_events(), 0)
	t.equal(composer(app), "Keep my work")
end)
