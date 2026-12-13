-- Ported Workspace conflicts surface: repo/path/side binding, agent resolve,
-- stale-revision rejection, and local denial errors.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.has_text, ui.assert_default_root

local function two_repo_conflicts_snapshot(revision, resolving, notice)
	return {
		ProjectWorkspace = {
			project = "heiko-agent",
			revision = revision,
			repo_names = { "api", "web" },
			runs = {
				{
					run = "retry-after",
					title = "Retry backoff",
					status = "in_progress",
					running = false,
					excluded = false,
					touched_repos = { "api", "web" },
					conflicted = true,
				},
				{
					run = "rotation-jitter",
					title = "Rotation jitter",
					status = "in_review",
					running = false,
					excluded = false,
					touched_repos = { "api", "web" },
					conflicted = true,
				},
			},
			conflicts = {
				{
					repo = "api",
					path = "src/retry.rs",
					colliding_runs = { "retry-after", "rotation-jitter" },
					resolution_state = "ready_to_apply",
				},
				{
					repo = "web",
					path = "src/retry.rs",
					colliding_runs = { "rotation-jitter" },
					resolution_state = "markerless_needs_choice",
				},
			},
			resolving_with_agent = resolving == true,
			last_notice = notice,
		},
	}
end

local function find_buttons_by_label(app, label, min_x)
	local out = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == label and (min_x == nil or el.x >= min_x) then
			table.insert(out, el)
		end
	end
	table.sort(out, function(a, b)
		if a.y == b.y then
			return a.x < b.x
		end
		return a.y < b.y
	end)
	return out
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_workspace_conflicts " .. mode .. " binds repo, path, side choice, agent resolve, and keeps rejection error local",
		function(app)
			app[mode](app)
			app:open("client-inbox")
			app:open("workspace-conflict")
			app:host_update(two_repo_conflicts_snapshot(20, false, nil))
			app:take_events()
			require_client_root(app)

			local min_x = mode == "desktop" and 244 or nil
			app:assert_route("Workspace")
			app:assert_layout_clean()
			ui.quiet(app)

			-- Both repos with the same filename render distinct labels.
			t.equal(has_text(app, "api/src/retry.rs", min_x), true, "api path shown")
			t.equal(has_text(app, "web/src/retry.rs", min_x), true, "web path shown")

			-- Apply working-copy resolution on api/src/retry.rs.
			click_button(app, "Apply resolution", min_x)
			local apply_events = app:take_events()
			t.equal(#apply_events, 1, "apply emits one event")
			local apply = apply_events[1].ApplyManualWorkspaceResolution
			assert(apply ~= nil, "expected ApplyManualWorkspaceResolution")
			t.equal(apply.project, "heiko-agent")
			t.equal(apply.repo, "api")
			t.equal(apply.path, "src/retry.rs")
			t.equal(apply.choice, "working_copy")

			-- Conflict is never optimistically removed before a host snapshot arrives.
			t.equal(has_text(app, "api/src/retry.rs", min_x), true, "conflict stays until host confirms")

			-- Markerless Keep file and Delete file bind web/src/retry.rs with exact side choice.
			click_button(app, "Keep file", min_x)
			local keep_events = app:take_events()
			t.equal(#keep_events, 1, "keep emits one event")
			local keep = keep_events[1].ApplyManualWorkspaceResolution
			assert(keep ~= nil, "expected ApplyManualWorkspaceResolution for keep")
			t.equal(keep.repo, "web")
			t.equal(keep.path, "src/retry.rs")
			t.equal(keep.choice, "keep_present")

			click_button(app, "Delete file", min_x)
			local delete_events = app:take_events()
			t.equal(#delete_events, 1, "delete emits one event")
			local del = delete_events[1].ApplyManualWorkspaceResolution
			assert(del ~= nil, "expected ApplyManualWorkspaceResolution for delete")
			t.equal(del.repo, "web")
			t.equal(del.path, "src/retry.rs")
			t.equal(del.choice, "delete")

			-- Desktop exposes file-specific Open in editor; phone omits it.
			if mode == "desktop" then
				local editors = find_buttons_by_label(app, "Open in editor", min_x)
				t.equal(#editors, 2, "desktop exposes Open in editor for each conflicted file")
				app:assert_hittable(editors[2].id)
				app:click(editors[2].id)
				local open_events = app:take_events()
				t.equal(#open_events, 1, "open in editor emits one event")
				local open = open_events[1].OpenProjectInEditor
				assert(open ~= nil, "expected OpenProjectInEditor")
				t.equal(open.project, "heiko-agent")
				t.equal(open.file, { "web", "src/retry.rs" })
			else
				assert(find_button(app, "Open in editor", nil) == nil, "phone omits Open in editor")
			end

			-- Resolve with agent emits exact payload with bound model.
			local resolve_buttons = find_buttons_by_label(app, "Resolve with agent", min_x)
			assert(#resolve_buttons >= 1, "expected Resolve with agent button")
			local surface_resolve = resolve_buttons[#resolve_buttons]
			app:assert_hittable(surface_resolve.id)
			app:click(surface_resolve.id)
			local agent_events = app:take_events()
			t.equal(#agent_events, 1, "resolve with agent emits one event")
			local resolve = agent_events[1].ResolveWorkspaceConflictsWithAgent
			assert(resolve ~= nil, "expected ResolveWorkspaceConflictsWithAgent")
			t.equal(resolve.project, "heiko-agent")
			assert(type(resolve.model) == "table", "expected bound model payload")

			-- Host denial keeps the conflict and displays the rejection error locally.
			app:host_update(
				two_repo_conflicts_snapshot(21, false, "Could not apply resolution: markers remain.")
			)
			t.equal(
				has_text(app, "Could not apply resolution: markers remain.", min_x),
				true,
				"local rejection error remains visible"
			)
			t.equal(has_text(app, "api/src/retry.rs", min_x), true, "conflict remains visible on denial")
			app:assert_layout_clean()
		end
	)
end

t.screen(
	"client_workspace_conflicts rejects stale revision after refresh/resolve, prevents duplicate agent launch, and keeps conflict on denial",
	function(app)
		app:desktop()
		app:open("client-inbox")
		app:open("workspace-conflict")
		app:host_update(two_repo_conflicts_snapshot(30, false, nil))
		app:take_events()
		require_client_root(app)

		-- Capture Apply and Resolve button IDs at revision 30 before a refresh arrives.
		local stale_apply = assert(find_button(app, "Apply resolution", 244), "expected Apply resolution")
		local stale_resolve = assert(find_button(app, "Resolve with agent", 244), "expected Resolve with agent")

		-- Host marks resolving_with_agent = true and bumps revision with a denial message.
		app:host_update(
			two_repo_conflicts_snapshot(31, true, "Resolution denied while agent is running.")
		)
		app:take_events()

		-- Duplicate agent launch is prevented: no Resolve with agent button is hittable.
		assert(
			find_button(app, "Resolve with agent", 244) == nil,
			"Resolve with agent hidden while resolving_with_agent is true"
		)
		t.equal(
			has_text(app, "Resolution denied while agent is running.", 244),
			true,
			"denial notice shown"
		)
		t.equal(has_text(app, "api/src/retry.rs", 244), true, "conflict stays visible on denial")

		-- Clicking the stale Resolve button ID from revision 30 cannot launch a duplicate agent.
		pcall(function()
			app:click(stale_resolve.id)
		end)
		t.equal(#app:take_events(), 0, "stale resolve button cannot launch duplicate agent")

		-- After host resolves all conflicts, conflicts surface clears and stale handle stays inert.
		app:host_update({
			ProjectWorkspace = {
				project = "heiko-agent",
				revision = 32,
				repo_names = { "api", "web" },
			},
		})
		app:take_events()
		pcall(function()
			app:click(stale_apply.id)
		end)
		t.equal(#app:take_events(), 0, "resolved snapshot rejects stale handle")
		app:assert_layout_clean()
	end
)

t.screen("client_workspace_conflicts preserves legacy native root opt-in boundary", function(app)
	app:desktop()
	app:open("workspace-conflict")
	t.equal(app:root().kind, "native", "legacy workspace conflict screen stays on native root without opt-in")
end)
