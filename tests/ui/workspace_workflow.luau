-- Driver-backed counterparts to the Rust reducer properties. Exercise the
-- actual confirmation buttons and payloads without touching a repository.
local t = require("heiko").test
local g = t.gen
local project = "heiko-agent"
local targets = { "retry-after", "mutants-triage", "rotation-jitter" }
local title = "Clamp server retry-after to policy bounds"
local function click(app, id)
	app:assert_hittable(id)
	app:click(id)
end

local function present(app, id)
	for _, el in ipairs(app:elements()) do
		if el.id == id then return true end
	end
	return false
end

local function start(app, phone)
	if phone then app:phone() else app:desktop() end
	app:open("workspace-dirty")
	app:take_events()
	return { app = app, phone = phone, pending = false, target = targets[1] }
end

local function check(m)
	local app = m.app
	app:assert_route("Workspace")
	app:assert_layout_clean()
	t.equal(#app:take_events(), 0)
	if m.pending then
		app:assert_text("Moving changes to " .. m.target)
		for _, id in ipairs({ "ws-btn-move-to-run", "ws-btn-start-new-run", "ws-btn-discard" }) do
			t.equal(pcall(function() app:assert_hittable(id) end), false, id)
		end
	else
		app:assert_hittable("ws-btn-move-to-run")
		app:assert_text("Move to " .. m.target)
	end
end

local function pick(m, target)
	click(m.app, "ws-pick-target-" .. target)
	m.target = target
end

local function move(m)
	click(m.app, "ws-btn-move-to-run")
	local events = m.app:take_events()
	t.equal(#events, 1)
	local event = events[1].MoveWorkspaceToRun
	t.equal(event.project, project)
	t.equal(event.title, title)
	t.equal(event.target_run, m.target)
	t.equal(type(event.request), "string")
	m.pending = event.request
end

local function reject(m)
	m.app:host_update({ ProjectWorkspaceRejected = {
		project = project, operation = "move", request = m.pending, error = "offline",
	} })
	m.app:assert_text("offline")
	m.pending = false
end

local function resize(m)
	m.phone = not m.phone
	if m.phone then m.app:phone() else m.app:desktop() end
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("workspace workflow moves only to the selected run on " .. mode, function(app)
		local m = start(app, mode == "phone")
		for _, target in ipairs(targets) do
			pick(m, target)
			check(m)
			move(m)
			check(m)
			resize(m)
			check(m)
			reject(m)
			check(m)
		end
	end)

	t.screen("workspace workflow ignores a peer run during extraction on " .. mode, function(app)
		start(app, mode == "phone")
		click(app, "ws-btn-start-new-run")
		local events = app:take_events()
		t.equal(#events, 1)
		local ask = events[1].StartRunFromWorkspace
		t.equal(ask.project, project)
		t.equal(ask.title, title)
		t.equal(type(ask.request), "string")
		t.equal(#ask.request > 0, true)
		app:seed_run({ id = "peer", title = title, project = project, request = "foreign" })
		app:assert_route("Workspace")
		app:assert_visible("ws-extract-handoff")
		t.equal(pcall(function() app:assert_hittable("ws-btn-start-new-run") end), false)
		app:seed_run({ id = "ours", title = title, project = project, request = ask.request })
		app:assert_route('Run(RunId("ours"))')
		t.equal(#app:take_events(), 0)
	end)

	t.screen("workspace workflow scopes discard to reviewed edits on " .. mode, function(app)
		start(app, mode == "phone")
		click(app, "ws-btn-discard")
		click(app, "ws-btn-cancel-discard")
		t.equal(present(app, "ws-discard-confirm"), false)
		local function replace(revision, path)
			app:host_update({ ProjectWorkspace = {
				project = project, revision = revision, repo_names = { project },
				dirty_files = { { repo = project, path = path, kind = "added", added = 1, removed = 0 } },
			} })
		end
		replace(20, "old.rs")
		click(app, "ws-btn-discard")
		app:assert_visible("ws-discard-confirm")
		replace(21, "new.rs")
		t.equal(present(app, "ws-discard-confirm"), false)
		click(app, "ws-btn-discard")
		t.equal(#app:take_events(), 0)
		click(app, "ws-btn-confirm-discard")
		local events = app:take_events()
		t.equal(#events, 1)
		local discard = events[1].DiscardWorkspaceEdits
		t.equal(discard.project, project)
		t.equal(discard.expected.dirty_files, { { project, "new.rs", "added", 1, 0 } })
		t.equal(present(app, "ws-discard-confirm"), false)
	end)
end

t.screen_machine("workspace workflow guards pending moves across failures and resize", {
	init = function(draw, app) return start(app, draw(g.booleans())) end,
	steps = 10,
	invariant = check,
	rules = {
		pick = function(m, draw)
			t.assume(not m.pending)
			pick(m, draw(g.sampled_from(targets)))
		end,
		move = function(m)
			t.assume(not m.pending)
			move(m)
		end,
		reject = function(m)
			t.assume(m.pending)
			reject(m)
		end,
		resize = resize,
		cancelDiscard = function(m)
			t.assume(not m.pending)
			click(m.app, "ws-btn-discard")
			click(m.app, "ws-btn-cancel-discard")
			t.equal(present(m.app, "ws-discard-confirm"), false)
		end,
	},
}, { cases = 12 })
