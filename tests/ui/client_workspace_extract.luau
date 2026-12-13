-- Ported Workspace `Start new run from changes` with correlated feedback (#352).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.has_text, ui.assert_default_root

local project = "heiko-agent"
local title = "Clamp server retry-after to policy bounds"

local function open_client_dirty(app, mode)
	app[mode](app)
	app:open("client-inbox")
	app:open("workspace-dirty")
	app:take_events()
	require_client_root(app, "Workspace")
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_workspace_extract " .. mode .. " correlates peer run, preserves edits on failure, and navigates on match",
		function(app)
			open_client_dirty(app, mode)
			local min_x = mode == "desktop" and 244 or nil
			app:assert_layout_clean()
			ui.quiet(app)

			-- Attempt 1: Start new run from workspace changes.
			click_button(app, "Create run from changes", min_x)
			local first_events = app:take_events()
			t.equal(#first_events, 1, "Start emits one StartRunFromWorkspace event")
			local first = first_events[1].StartRunFromWorkspace
			assert(first ~= nil, "expected StartRunFromWorkspace")
			t.equal(first.project, project)
			t.equal(first.title, title)
			t.equal(type(first.request), "string")
			t.equal(#first.request > 0, true)

			-- Pending disables repeat start and shows handoff status.
			assert(find_button(app, "Create run from changes", min_x) == nil, "pending disables Start button")
			t.equal(has_text(app, "Creating run from changes…", min_x), true, "pending handoff feedback visible")

			-- Unrelated peer run must not hijack navigation or settle pending extraction.
			app:seed_run({ id = "peer", title = title, project = project, request = "foreign" })
			app:assert_route("Workspace")
			assert(find_button(app, "Create run from changes", min_x) == nil, "peer run leaves Start pending")
			ui.quiet(app)

			-- Rejection surfaces error, restores Start button, and preserves commit title.
			app:host_update({
				ProjectWorkspaceRejected = {
					project = project,
					operation = "extract",
					request = first.request,
					error = "offline",
				},
			})
			app:assert_route("Workspace")
			app:assert_text("offline")
			app:assert_text(title)
			assert(find_button(app, "Create run from changes", min_x) ~= nil, "rejection re-enables Start button")

			-- Attempt 2: Retry with preserved title, ignore peer run, navigate on matching run.
			click_button(app, "Create run from changes", min_x)
			local retry_events = app:take_events()
			t.equal(#retry_events, 1, "Retry emits one StartRunFromWorkspace event")
			local retry = retry_events[1].StartRunFromWorkspace
			assert(retry ~= nil, "expected retry StartRunFromWorkspace")
			t.equal(retry.project, project)
			t.equal(retry.title, title)
			t.equal(retry.request == first.request, false, "retry generates a fresh request id")

			-- Late reply for attempt 1 must not hijack navigation or settle attempt 2.
			app:seed_run({ id = "stale-attempt-1", title = title, project = project, request = first.request })
			app:assert_route("Workspace")
			assert(find_button(app, "Create run from changes", min_x) == nil, "stale attempt 1 leaves attempt 2 pending")

			-- Matching reply for attempt 2 navigates to the created run with zero extra events.
			app:seed_run({ id = "ours", title = title, project = project, request = retry.request })
			app:assert_route('Run(RunId("ours"))')
			ui.quiet(app)
		end
	)
end

t.screen("client_workspace_extract hides Start when workspace is clean", function(app)
	app:desktop()
	app:open("client-inbox")
	app:open("workspace-clean")
	app:take_events()
	require_client_root(app, "Workspace")
	assert(find_button(app, "Create run from changes", 244) == nil, "clean workspace omits Start button")
	app:assert_layout_clean()
	ui.quiet(app)
end)

t.screen("client_workspace_extract preserves legacy native root opt-in boundary", function(app)
	app:desktop()
	app:open("workspace-dirty")
	t.equal(app:root().kind, "native", "legacy workspace screen stays on native root without opt-in")
end)
