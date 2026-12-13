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

local source = { id = "source-id", name = "source-repo", branch = "trunk" }
local other = { id = "other-id", name = "other-repo", branch = "dev" }

local function publish(app, source_owner, reorder, third)
	local alpha = { id = "team-alpha", name = "Alpha team", repos = { other } }
	local beta = { id = "team-beta", name = "Beta team" }
	local gamma = { id = "team-gamma", name = "Gamma team" }
	if source_owner == "team-alpha" then
		alpha.repos = if reorder then { other, source } else { source, other }
	else
		gamma.repos = { source }
	end
	app:seed_catalog({ projects = if third then { alpha, beta, gamma } else { alpha, beta } })
end

local function click(app, label)
	app:assert_hittable(label)
	app:click(label)
end

local function command(app, kind, name, id, owner)
	local events = app:take_events()
	t.equal(#events, 1)
	local event = assert(events[1][kind])
	t.equal(event.repo, name)
	t.equal(event.scope.repository, id)
	t.equal(event.scope.owner, owner)
	t.equal(type(event.scope.request), "string")
	return event
end

local function complete(app, event, error)
	app:host_update({ RepositoryFinished = { scope = event.scope, error = error } })
end

for _, layout in ipairs({"desktop", "phone"}) do
	t.screen("client_repository_rows " .. layout .. " reorders and moves the exact repository", function(app)
		app[layout](app)
		app:open("client-repositories")
		publish(app, "team-alpha", false, true)
		t.equal(app:root().owner.package, "heiko-default-root")
		app:assert_hittable("Add a repository")
		click(app, "source-repo")
		app:assert_text("Branch: trunk")
		app:assert_text("Project: Alpha team")
		publish(app, "team-alpha", true, true)
		app:assert_text("Branch: trunk")
		click(app, "Move to project")
		click(app, "Move to Gamma team")
		local moved = command(app, "MoveRepo", "source-repo", "source-id", "team-alpha")
		t.equal(moved.project, "team-gamma")
		app:assert_text("Moving…")
		complete(app, moved)
		publish(app, "team-gamma", true, true)
		app:assert_route("Repositories")
		app:assert_text("Branch: trunk")
		app:assert_text("Project: Gamma team")
		click(app, "Update")
		local update = command(app, "UpdateRepo", "source-repo", "source-id", "team-gamma")
		complete(app, moved, "obsoleted move")
		app:assert_text("Updating…")
		t.equal(pcall(function() app:assert_text("obsoleted move") end), false)
		complete(app, update)
		app:assert_layout_clean()
	end)

	t.screen("client_repository_rows " .. layout .. " keeps independent errors and pending retries", function(app)
		app[layout](app)
		app:open("client-repositories")
		publish(app, "team-alpha", false, true)

		click(app, "source-repo")
		click(app, "Move to project")
		click(app, "Back to repositories")
		click(app, "Update")
		local first = command(app, "UpdateRepo", "source-repo", "source-id", "team-alpha")
		t.equal(pcall(function() app:assert_hittable("Update") end), false)
		t.equal(#app:take_events(), 0)
		complete(app, first, "Source update failed")
		app:assert_text("Source update failed")
		click(app, "Update")
		local retry = command(app, "UpdateRepo", "source-repo", "source-id", "team-alpha")
		t.equal(retry.scope.request == first.scope.request, false)
		complete(app, first, "obsolete failure")
		app:assert_text("Updating…")
		complete(app, retry, "Source retry failed")

		click(app, "other-repo")
		click(app, "Update")
		local other_event = command(app, "UpdateRepo", "other-repo", "other-id", "team-alpha")
		complete(app, other_event, "Other update failed")
		complete(app, first)
		app:assert_text("Other update failed")
		click(app, "source-repo")
		app:assert_text("Source retry failed")
		click(app, "Move to project")
		click(app, "Back to repositories")
		click(app, "Move to project")
		publish(app, "team-alpha", true, false)
		t.equal(pcall(function() app:assert_hittable("Move to Gamma team") end), false)
		t.equal(#app:take_events(), 0)
		click(app, "Back to repositories")
		app:assert_text("Source retry failed")
	end)
end

t.screen("client_repository_rows search opens the offscreen selected repository", function(app)
	app:phone()
	app:open("client-search")
	local repos = {}
	for n = 1, 55 do repos[n] = "unique-repository-" .. n end
	app:seed_catalog({ projects = { { id = "team", repos = repos } } })
	click(app, "Search")
	app:type("unique-repository-55")
	app:key("enter")
	app:assert_route("Repositories")
	app:assert_hittable("unique-repository-55")
	app:assert_hittable("Update")
	app:assert_text("Branch: main")
	repos[55] = nil
	app:seed_catalog({ projects = { { id = "team", repos = repos } } })
	t.equal(pcall(function() app:assert_hittable("Update") end), false)
end)
