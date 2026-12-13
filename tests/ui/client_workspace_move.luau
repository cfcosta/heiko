-- Ported Workspace `Your changes` move, dependency choice, discard confirmation,
-- and commit-title flow.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local g = t.gen
local find_button, click_button, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.has_text, ui.assert_default_root

local project = "heiko-agent"
local targets = { "retry-after", "mutants-triage", "rotation-jitter" }

local function open_client_dirty(app, mode)
	app[mode](app)
	app:open("client-inbox")
	app:open("workspace-dirty")
	app:take_events()
	require_client_root(app, "Workspace")
end

local function make_runs(order)
	local out = {}
	for _, id in ipairs(order) do
		table.insert(out, {
			run = id,
			title = id,
			status = "in_progress",
			running = false,
			excluded = false,
			conflicted = false,
		})
	end
	return out
end

local function dirty_update(revision, order, extra)
	local snap = {
		project = project,
		revision = revision,
		repo_names = { project },
		runs = make_runs(order),
		dirty_files = {
			{ repo = project, path = "src/retry.rs", kind = "modified", added = 5, removed = 1 },
		},
		dirty_added = 5,
		dirty_removed = 1,
	}
	if extra ~= nil then
		for k, v in pairs(extra) do
			snap[k] = v
		end
	end
	return { ProjectWorkspace = snap }
end

local function replace_commit_title(app, next_title)
	app:assert_visible("ws-commit-title-input")
	app:click("ws-commit-title-input")
	local input = ui.find_by_id(app, "ws-commit-title-input")
	local existing = (input and input.text) or ""
	for _ = 1, #existing do
		app:key("right")
	end
	for _ = 1, #existing do
		app:key("backspace")
	end
	app:type(next_title)
	app:assert_text(next_title)
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_workspace_move " .. mode .. " picks reordered target, sets title, resolves dependency, rejects, retries, and cancels queued",
		function(app)
			open_client_dirty(app, mode)
			local min_x = mode == "desktop" and 244 or nil
			app:assert_layout_clean()
			ui.quiet(app)

			-- Reorder targets and pick a reordered target.
			app:host_update(dirty_update(20, { "rotation-jitter", "mutants-triage", "retry-after" }))
			click_button(app, "Target mutants-triage", min_x)
			ui.quiet(app)

			-- Set commit title via the native commit-title slot.
			replace_commit_title(app, "Add jitter cap")

			-- Move to selected target -> reject -> retry.
			click_button(app, "Move to mutants-triage", min_x)
			local first_events = app:take_events()
			t.equal(#first_events, 1, "Move emits one event")
			local first = first_events[1].MoveWorkspaceToRun
			assert(first ~= nil, "expected MoveWorkspaceToRun")
			t.equal(first.project, project)
			t.equal(first.target_run, "mutants-triage")
			t.equal(first.title, "Add jitter cap")
			t.equal(type(first.request), "string")

			-- Rejection restores controls and surfaces error.
			app:host_update({
				ProjectWorkspaceRejected = {
					project = project,
					operation = "move",
					request = first.request,
					error = "offline",
				},
			})
			app:assert_text("offline")
			click_button(app, "Move to mutants-triage", min_x)
			local retry_events = app:take_events()
			t.equal(#retry_events, 1, "Retry emits one event")
			local retry = retry_events[1].MoveWorkspaceToRun
			assert(retry ~= nil, "expected retry MoveWorkspaceToRun")
			t.equal(retry.target_run, "mutants-triage")
			t.equal(retry.title, "Add jitter cap")
			t.equal(retry.request == first.request, false, "retry uses a fresh request id")

			-- Reject retry so controls are free, then resolve a dependency prompt.
			app:host_update({
				ProjectWorkspaceRejected = {
					project = project,
					operation = "move",
					request = retry.request,
					error = "still offline",
				},
			})
			app:host_update(dirty_update(21, { "rotation-jitter", "mutants-triage", "retry-after" }, {
				dependency_block = {
					blocking_runs = { "retry-after" },
					paths = { "src/retry.rs" },
					commit_title = "Fallback",
				},
			}))
			click_button(app, "Fork from retry-after", min_x)
			local dep_events = app:take_events()
			t.equal(#dep_events, 1, "Dependency fork emits one event")
			local fork = dep_events[1].ForkRunFromWorkspaceDependency
			assert(fork ~= nil, "expected ForkRunFromWorkspaceDependency")
			t.equal(fork.project, project)
			t.equal(fork.parent_run, "retry-after")
			t.equal(fork.title, "Add jitter cap")

			-- Queued route can be cancelled from the active surface/rail.
			app:host_update(dirty_update(22, { "rotation-jitter", "mutants-triage", "retry-after" }, {
				queued_route = {
					target_run = "mutants-triage",
					commit_title = "Add jitter cap",
					file_count = 1,
				},
			}))
			local cancel_label = mode == "phone" and "Cancel queued move" or "Cancel"
			click_button(app, cancel_label, min_x)
			local cancel_events = app:take_events()
			t.equal(#cancel_events, 1, "Cancel queued emits one event")
			assert(cancel_events[1].CancelQueuedWorkspaceRoute ~= nil, "expected CancelQueuedWorkspaceRoute")
			t.equal(cancel_events[1].CancelQueuedWorkspaceRoute.project, project)
			app:assert_layout_clean()
		end
	)
end

t.screen(
	"client_workspace_move drops target mid-queue, ignores stale result, keeps newer title, and emits zero events on resize",
	function(app)
		open_client_dirty(app, "desktop")
		local min_x = 244

		-- Start move to retry-after.
		click_button(app, "Move to retry-after", min_x)
		local first_events = app:take_events()
		t.equal(#first_events, 1)
		local first = first_events[1].MoveWorkspaceToRun
		assert(first ~= nil)

		-- Stale rejection for an unknown request must not unlock the pending move.
		app:host_update({
			ProjectWorkspaceRejected = {
				project = project,
				operation = "move",
				request = "stale-request-id",
				error = "stale error",
			},
		})
		assert(find_button(app, "Move to retry-after", min_x) == nil, "stale rejection must not re-enable move")

		-- Drop retry-after from the snapshot while pending and update title.
		app:host_update(dirty_update(30, { "mutants-triage", "rotation-jitter" }))
		replace_commit_title(app, "Newer title after drop")

		-- Resize desktop -> phone -> desktop emits zero events and preserves newer title.
		app:phone()
		ui.quiet(app)
		app:assert_text("Newer title after drop")
		app:assert_layout_clean()

		app:desktop()
		ui.quiet(app)
		app:assert_text("Newer title after drop")
		app:assert_layout_clean()

		-- Surviving target can be moved with the newer title (and stale late rejection for dropped request is ignored).
		app:host_update({
			ProjectWorkspaceRejected = {
				project = project,
				operation = "move",
				request = first.request,
				error = "target dropped",
			},
		})
		click_button(app, "Target mutants-triage", min_x)
		click_button(app, "Move to mutants-triage", min_x)
		local retry_events = app:take_events()
		t.equal(#retry_events, 1)
		local retry = retry_events[1].MoveWorkspaceToRun
		assert(retry ~= nil)
		t.equal(retry.target_run, "mutants-triage")
		t.equal(retry.title, "Newer title after drop")
	end
)

t.screen_machine("client_workspace_move machine replays workspace move, dependency, discard, and resize transitions", {
	init = function(draw, app)
		local phone = draw(g.booleans())
		open_client_dirty(app, phone and "phone" or "desktop")
		return {
			app = app,
			phone = phone,
			pending = false,
			target = targets[1],
			confirming = false,
			dep = false,
			rev = 40,
		}
	end,
	steps = 10,
	invariant = function(m)
		local app = m.app
		require_client_root(app, "Workspace")
		app:assert_layout_clean()
		t.equal(#app:take_events(), 0)
		local min_x = if m.phone then nil else 244
		if m.pending then
			assert(find_button(app, "Move to " .. m.target, min_x) == nil, "pending move disables Move button")
			assert(find_button(app, "Create run from changes", min_x) == nil, "pending move disables Extract button")
			assert(find_button(app, "Discard", min_x) == nil, "pending move disables Discard button")
		else
			assert(find_button(app, "Move to " .. m.target, min_x) ~= nil, "idle state exposes Move button")
		end
	end,
	rules = {
		pick = function(m, draw)
			t.assume(not m.pending)
			local next_target = draw(g.sampled_from(targets))
			local min_x = if m.phone then nil else 244
			click_button(m.app, "Target " .. next_target, min_x)
			m.target = next_target
		end,
		move = function(m)
			t.assume(not m.pending)
			local min_x = if m.phone then nil else 244
			click_button(m.app, "Move to " .. m.target, min_x)
			local events = m.app:take_events()
			t.equal(#events, 1)
			local ev = events[1].MoveWorkspaceToRun
			assert(ev ~= nil)
			t.equal(ev.target_run, m.target)
			m.pending = ev.request
			m.confirming = false
		end,
		reject = function(m)
			t.assume(m.pending ~= false)
			m.app:host_update({
				ProjectWorkspaceRejected = {
					project = project,
					operation = "move",
					request = m.pending,
					error = "offline",
				},
			})
			m.pending = false
		end,
		discard_toggle = function(m)
			t.assume(not m.pending)
			local min_x = if m.phone then nil else 244
			if not m.confirming then
				click_button(m.app, "Discard", min_x)
				assert(find_button(m.app, "Confirm discard", min_x) ~= nil)
				m.confirming = true
			else
				click_button(m.app, "Cancel discard", min_x)
				assert(find_button(m.app, "Confirm discard", min_x) == nil)
				m.confirming = false
			end
		end,
		dependency_dismiss = function(m)
			t.assume(not m.pending and not m.dep)
			m.rev = m.rev + 1
			m.app:host_update(dirty_update(m.rev, targets, {
				dependency_block = {
					blocking_runs = { m.target },
					paths = { "src/retry.rs" },
					commit_title = "Dep title",
				},
			}))
			local min_x = if m.phone then nil else 244
			click_button(m.app, "Dismiss dependency", min_x)
			local events = m.app:take_events()
			t.equal(#events, 1)
			assert(events[1].DismissWorkspaceDependency ~= nil)
			m.rev = m.rev + 1
			m.app:host_update(dirty_update(m.rev, targets))
			m.confirming = false
		end,
		resize = function(m)
			m.phone = not m.phone
			if m.phone then
				m.app:phone()
			else
				m.app:desktop()
			end
		end,
	},
}, { cases = 12 })

t.screen("client_workspace_move preserves legacy native root opt-in boundary", function(app)
	app:desktop()
	app:open("workspace-dirty")
	t.equal(app:root().kind, "native", "legacy workspace screen stays on native root without opt-in")
end)
