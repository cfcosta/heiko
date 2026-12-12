-- Repository rows, routing to setup, and action payloads.
local heiko = require("heiko")
local t = heiko.test

t.screen("repositories screen expands a row and emits UpdateRepo, MoveRepo, and RemoveRepo", function(app)
	app:desktop()
	app:open("repositories")
	app:assert_visible("add-repository")
	app:assert_layout_clean()

	local first_repo = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 5) == "repo-" then
			first_repo = el
			break
		end
	end
	t.equal(first_repo ~= nil, true, "repositories screen lists repo rows")

	local repo_name = string.sub(first_repo.id, 6)
	local update_id = "repo-update-" .. repo_name
	local remove_id = "repo-remove-" .. repo_name
	local move_prefix = "repo-move-" .. repo_name .. "-"

	app:click(first_repo.id)
	app:assert_text("Branch:")
	app:assert_visible(update_id)
	app:assert_visible(remove_id)
	app:assert_layout_clean()

	-- Click Update and assert WorkspaceEvent::UpdateRepo is emitted.
	app:take_events()
	app:click(update_id)
	local update_events = app:take_events()
	local saw_update = false
	for _, ev in ipairs(update_events) do
		if type(ev) == "table" and ev.UpdateRepo ~= nil and ev.UpdateRepo.repo == repo_name then
			saw_update = true
		end
	end
	t.equal(saw_update, true, "clicking Update emits UpdateRepo for " .. repo_name)

	-- The demo has multiple projects. Require and exercise the Move button.
	local move_btn = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, #move_prefix) == move_prefix then
			move_btn = el
			break
		end
	end
	t.equal(move_btn ~= nil, true, "a repository can move to another project")
	do
		app:take_events()
		app:click(move_btn.id)
		local move_events = app:take_events()
		local saw_move = false
		for _, ev in ipairs(move_events) do
			if type(ev) == "table" and ev.MoveRepo ~= nil and ev.MoveRepo.repo == repo_name then
				saw_move = true
			end
		end
		t.equal(saw_move, true, "clicking Move emits MoveRepo for " .. repo_name)
	end

	-- Click Remove and assert WorkspaceEvent::RemoveRepo is emitted.
	app:take_events()
	app:click(remove_id)
	local remove_events = app:take_events()
	local saw_remove = false
	for _, ev in ipairs(remove_events) do
		if type(ev) == "table" and ev.RemoveRepo ~= nil and ev.RemoveRepo.repo == repo_name then
			saw_remove = true
		end
	end
	t.equal(saw_remove, true, "clicking Remove emits RemoveRepo for " .. repo_name)

	-- Verify expanded repo row stays clean on narrow (720px) and phone (390px) widths.
	app:resize(720, 900)
	app:assert_layout_clean()

	app:phone()
	app:assert_layout_clean()
end)

t.screen("Repositories shows branch and row actions", function(app)
	app:desktop()
	app:open("repositories")
	app:assert_layout_clean()
	app:assert_visible("Add a repository")

	app:open("repository-open")
	app:assert_layout_clean()
	app:assert_visible("Add a repository")
end)

t.screen("repositories screen expands row details and Add a repository enters setup", function(app)
	app:desktop()
	app:open("repositories")
	app:assert_visible("add-repository")

	local first_repo = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 5) == "repo-" then
			first_repo = el
			break
		end
	end
	t.equal(first_repo ~= nil, true, "repositories screen lists repo rows")

	app:click(first_repo.id)
	app:assert_text("Branch:")
	app:assert_layout_clean()

	app:click("add-repository")
	t.equal(string.sub(app:route(), 1, 6), "Setup(", "Add a repository enters Setup flow")
	app:assert_layout_clean()
end)

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(mode .. " can move a repository to the third project", function(app)
		app[mode](app)
		app:open("repositories")
		app:click("repo-heiko-agent")
		app:assert_hittable("repo-move-heiko-agent-docbert")
		app:assert_hittable("repo-move-heiko-agent-homelab")
		for _, el in ipairs(app:elements()) do
			t.equal(el.id ~= "repo-move-heiko-agent-heiko-agent", true)
		end
		app:take_events()
		app:click("repo-move-heiko-agent-homelab")
		t.equal(app:take_events(), { { MoveRepo = { repo = "heiko-agent", project = "homelab" } } })
	end)
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(mode .. " clone and retry use the selected project ID", function(app)
		app[mode](app)
		app:open("repositories")
		app:seed_catalog({
			pull_requests = true,
			projects = { { id = "project-7", name = "Acme team" } },
		})
		app:take_events()
		app:click("add-repository")
		app:assert_route("Setup(Repos)")
		t.equal(app:take_events(), { "RefreshRepos" })
		app:click("setup-cancel")
		app:assert_route("Repositories")
		app:click("add-repository")
		app:host_update({ Setup = { Repos = {
			{ name = "team/lib", description = "Library", branch = "main", selected = true },
		} } })
		app:take_events()
		app:click("clone")
		local expected = { { CloneRepos = { repos = { "team/lib" }, into = { Project = "project-7" } } } }
		t.equal(app:take_events(), expected)
		app:host_update({ Setup = { CloneForProject = {
			project = "project-8", clone = { name = "team/lib", state = "Ready" },
		} } })
		app:assert_route("Setup(Repos)")
		app:host_update({ Setup = { CloneForProject = {
			project = "project-7", clone = { name = "team/lib", state = { Failed = "Offline" } },
		} } })
		app:assert_text("Offline")
		app:click("clone-retry-0")
		t.equal(app:take_events(), expected)
		app:host_update({ Repo = {
			project = { id = "project-7", name = "Acme team", repos = { "repo-123" } },
			repo = { id = "repo-123", project = "project-7", name = "lib", path = "/mock/lib" },
		} })
		app:host_update({ Setup = { CloneForProject = {
			project = "project-7", clone = { name = "team/lib", state = "Ready", id = "repo-123" },
		} } })
		app:assert_route("Repositories")
		app:assert_hittable("repo-lib")
	end)
end

t.screen("canceling the repository picker without a forge session returns to Repositories", function(app)
	app:desktop()
	app:open("repositories")
	app:seed_catalog({ pull_requests = false, projects = { { id = "team" } } })
	app:click("add-repository")
	app:assert_route("Setup(Repos)")
	app:click("setup-cancel")
	app:assert_route("Repositories")
end)

t.screen("removed clone destination cannot become a new project", function(app)
	app:desktop()
	app:open("repositories")
	app:seed_catalog({ pull_requests = true, projects = { { id = "project-7" } } })
	app:click("add-repository")
	app:host_update({ Setup = { Repos = {
		{ name = "team/lib", description = "Library", branch = "main", selected = true },
	} } })
	app:seed_catalog({ pull_requests = true, projects = { { id = "project-8" } } })
	app:take_events()
	app:click("clone")
	t.equal(#app:take_events(), 0)
	app:click("setup-cancel")
	app:assert_route("Repositories")
end)
