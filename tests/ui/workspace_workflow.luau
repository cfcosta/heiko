-- Driver-backed counterparts to the Rust reducer properties. Exercise the
-- actual confirmation buttons and payloads without touching a repository.
local t = require("heiko").test
local ui = require("ui")
local g = t.gen
local project = "heiko-agent"
local targets = { "retry-after", "mutants-triage", "rotation-jitter" }
local title = "Clamp server retry-after to policy bounds"
local click = ui.click

local function present(app, id) return ui.find_by_id(app, id) ~= nil end

local function start(app, phone)
	if phone then app:phone() else app:desktop() end
	app:open("workspace-dirty")
	app:take_events()
	return { app = app, phone = phone, pending = false, target = targets[1] }
end

local function min_x_for(phone)
	return (not phone) and 244 or nil
end

local function check(m)
	local app = m.app
	local min_x = min_x_for(m.phone)
	app:assert_route("Workspace")
	app:assert_layout_clean()
	t.equal(#app:take_events(), 0)
	if m.pending then
		app:assert_text("Moving changes to " .. m.target)
		for _, label in ipairs({ "Move to " .. m.target, "Create run from changes", "Discard" }) do
			t.equal(ui.find_button(app, label, min_x), nil, label)
		end
	else
		local btn = assert(ui.find_button(app, "Move to " .. m.target, min_x), "missing Move to " .. m.target)
		app:assert_hittable(btn.id)
	end
end

local function pick(m, target)
	ui.click_button(m.app, "Target " .. target, min_x_for(m.phone))
	m.target = target
end

local function move(m)
	ui.click_button(m.app, "Move to " .. m.target, min_x_for(m.phone))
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
	local phone = mode == "phone"
	local min_x = min_x_for(phone)

	t.screen("workspace workflow moves only to the selected run on " .. mode, function(app)
		local m = start(app, phone)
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
		start(app, phone)
		ui.click_button(app, "Create run from changes", min_x)
		local events = app:take_events()
		t.equal(#events, 1)
		local ask = events[1].StartRunFromWorkspace
		t.equal(ask.project, project)
		t.equal(ask.title, title)
		t.equal(type(ask.request), "string")
		t.equal(#ask.request > 0, true)
		app:seed_run({ id = "peer", title = title, project = project, request = "foreign" })
		app:assert_route("Workspace")
		t.equal(ui.has_text(app, "Creating run from changes…", min_x), true)
		t.equal(ui.find_button(app, "Create run from changes", min_x), nil)
		app:seed_run({ id = "ours", title = title, project = project, request = ask.request })
		app:assert_route('Run(RunId("ours"))')
		t.equal(#app:take_events(), 0)
	end)

	t.screen("workspace workflow scopes discard to reviewed edits on " .. mode, function(app)
		start(app, phone)
		ui.click_button(app, "Discard", min_x)
		ui.click_button(app, "Cancel discard", min_x)
		t.equal(ui.find_button(app, "Confirm discard", min_x), nil)
		local function replace(revision, path)
			app:host_update({ ProjectWorkspace = {
				project = project, revision = revision, repo_names = { project },
				dirty_files = { { repo = project, path = path, kind = "added", added = 1, removed = 0 } },
			} })
		end
		replace(20, "old.rs")
		ui.click_button(app, "Discard", min_x)
		assert(ui.find_button(app, "Confirm discard", min_x) ~= nil, "Confirm discard visible")
		replace(21, "new.rs")
		t.equal(ui.find_button(app, "Confirm discard", min_x), nil)
		ui.click_button(app, "Discard", min_x)
		t.equal(#app:take_events(), 0)
		ui.click_button(app, "Confirm discard", min_x)
		local events = app:take_events()
		t.equal(#events, 1)
		local discard = events[1].DiscardWorkspaceEdits
		t.equal(discard.project, project)
		t.equal(discard.expected.dirty_files, { { project, "new.rs", "added", 1, 0 } })
		t.equal(ui.find_button(app, "Confirm discard", min_x), nil)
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
			local min_x = min_x_for(m.phone)
			ui.click_button(m.app, "Discard", min_x)
			ui.click_button(m.app, "Cancel discard", min_x)
			t.equal(ui.find_button(m.app, "Confirm discard", min_x), nil)
		end,
	},
}, { cases = 12 })
