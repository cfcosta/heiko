-- Repository rows, routing to setup, and action payloads.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local click = ui.click

local function find_repo_button(app, min_x)
	for _, el in ipairs(app:elements()) do
		if el.kind == "button"
			and (min_x == nil or el.x >= min_x)
			and el.text ~= "Add a repository"
			and el.text ~= "Add local folder"
			and el.text ~= "Update"
			and el.text ~= "Move to project"
			and el.text ~= "Remove"
			and el.text ~= "Back to repositories"
			and el.text ~= "Search"
			and el.text ~= "New run"
			and el.text ~= "Back"
			and el.text ~= "Menu"
			and el.text ~= "Inbox"
			and el.text ~= "Issues"
			and el.text ~= "Runs"
			and el.text ~= "More"
		then
			return el
		end
	end
	return nil
end

local function click_setup_cancel(app)
	local btn = ui.find_button(app, "Back to repositories") or ui.find_button(app, "Cancel")
	assert(btn ~= nil, "missing setup cancel button")
	app:assert_hittable(btn.id)
	app:click(btn.id)
end

local function click_clone_submit(app)
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.text, 1, 6) == "Clone " then
			app:assert_hittable(el.id)
			app:click(el.id)
			return
		end
	end
	error("missing Clone submit button")
end

t.screen("repositories screen expands a row and emits UpdateRepo, MoveRepo, and RemoveRepo", function(app)
	app:desktop()
	app:open("repositories")
	t.equal(ui.find_button(app, "Add a repository") ~= nil, true, "Add a repository button is visible")
	app:assert_layout_clean()

	local first_repo = find_repo_button(app, 244)
	t.equal(first_repo ~= nil, true, "repositories screen lists repo rows")
	local repo_name = first_repo.text

	ui.click(app, first_repo.id)
	app:assert_text("Branch:")
	t.equal(ui.find_button(app, "Update") ~= nil, true, "Update button is visible")
	t.equal(ui.find_button(app, "Remove") ~= nil, true, "Remove button is visible")
	app:assert_layout_clean()

	-- Click Update and assert WorkspaceEvent::UpdateRepo is emitted.
	app:take_events()
	ui.click_button(app, "Update")
	local update_events = app:take_events()
	local saw_update = false
	for _, ev in ipairs(update_events) do
		if type(ev) == "table" and ev.UpdateRepo ~= nil and ev.UpdateRepo.repo == repo_name then
			saw_update = true
		end
	end
	t.equal(saw_update, true, "clicking Update emits UpdateRepo for " .. repo_name)
	-- Finish the pending update so row actions re-enable.
	for _, ev in ipairs(update_events) do
		if type(ev) == "table" and ev.UpdateRepo ~= nil and ev.UpdateRepo.scope ~= nil then
			app:host_update({ RepositoryFinished = { scope = ev.UpdateRepo.scope } })
		end
	end

	-- The demo has multiple projects. Require and exercise the Move flow.
	ui.click_button(app, "Move to project")
	local move_btn = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.text, 1, 8) == "Move to " then
			move_btn = el
			break
		end
	end
	t.equal(move_btn ~= nil, true, "a repository can move to another project")
	do
		app:take_events()
		ui.click(app, move_btn.id)
		local move_events = app:take_events()
		local saw_move = false
		for _, ev in ipairs(move_events) do
			if type(ev) == "table" and ev.MoveRepo ~= nil and ev.MoveRepo.repo == repo_name then
				saw_move = true
			end
		end
		t.equal(saw_move, true, "clicking Move emits MoveRepo for " .. repo_name)
		for _, ev in ipairs(move_events) do
			if type(ev) == "table" and ev.MoveRepo ~= nil and ev.MoveRepo.scope ~= nil then
				app:host_update({ RepositoryFinished = { scope = ev.MoveRepo.scope } })
			end
		end
	end

	-- Return from destination picker if still open, then click Remove.
	if ui.find_button(app, "Back to repositories") ~= nil then
		ui.click_button(app, "Back to repositories")
	end
	app:take_events()
	ui.click_button(app, "Remove")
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
	t.equal(ui.find_button(app, "Add a repository") ~= nil, true, "Add a repository button is visible")

	local first_repo = find_repo_button(app, 244)
	t.equal(first_repo ~= nil, true, "repositories screen lists repo rows")

	ui.click(app, first_repo.id)
	app:assert_text("Branch:")
	app:assert_layout_clean()

	ui.click_button(app, "Add a repository")
	t.equal(string.sub(app:route(), 1, 6), "Setup(", "Add a repository enters Setup flow")
	app:assert_layout_clean()
end)

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(mode .. " can move a repository to the third project", function(app)
		app[mode](app)
		app:open("repositories")
		local min_x = if mode == "desktop" then 244 else 0
		ui.click_button(app, "heiko-agent", min_x)
		ui.click_button(app, "Move to project")
		app:assert_hittable("Move to docbert")
		app:assert_hittable("Move to homelab")
		t.equal(ui.find_button(app, "Move to heiko-agent"), nil)
		app:take_events()
		ui.click_button(app, "Move to homelab")
		local events = ui.events(app, "MoveRepo")
		t.equal(#events, 1)
		t.equal(events[1].repo, "heiko-agent")
		t.equal(events[1].project, "homelab")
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
		ui.click_button(app, "Add a repository")
		app:assert_route("Setup(Repos)")
		t.equal(app:take_events(), { "RefreshRepos" })
		click_setup_cancel(app)
		app:assert_route("Repositories")
		ui.click_button(app, "Add a repository")
		app:host_update({ Setup = { Repos = {
			{ name = "team/lib", description = "Library", branch = "main", selected = true },
		} } })
		app:take_events()
		click_clone_submit(app)
		local clones = ui.events(app, "CloneRepos")
		t.equal(#clones, 1)
		t.equal(clones[1].repos, { "team/lib" })
		t.equal(clones[1].into, { Project = "project-7" })
		app:host_update({ Setup = { CloneForProject = {
			project = "project-8", clone = { name = "team/lib", state = "Ready" }, request = clones[1].request,
		} } })
		app:assert_route("Setup(Repos)")
		app:host_update({ Setup = { CloneForProject = {
			project = "project-7", clone = { name = "team/lib", state = { Failed = "Offline" } }, request = clones[1].request,
		} } })
		app:assert_text("Could not clone repository.")
		ui.click_button(app, "Retry team/lib")
		local retries = ui.events(app, "CloneRepos")
		t.equal(#retries, 1)
		t.equal(retries[1].repos, { "team/lib" })
		t.equal(retries[1].into, { Project = "project-7" })
		app:host_update({ Repo = {
			project = { id = "project-7", name = "Acme team", repos = { "repo-123" } },
			repo = { id = "repo-123", project = "project-7", name = "lib", path = "/mock/lib" },
		} })
		app:host_update({ Setup = { CloneForProject = {
			project = "project-7", clone = { name = "team/lib", state = "Ready", id = "repo-123" }, request = retries[1].request,
		} } })
		app:assert_route("Repositories")
		local min_x = if mode == "desktop" then 244 else 0
		t.equal(ui.find_button(app, "lib", min_x) ~= nil, true, "cloned repository lib is listed")
	end)
end

t.screen("canceling the repository picker without a forge session returns to Repositories", function(app)
	app:desktop()
	app:open("repositories")
	app:seed_catalog({ pull_requests = false, projects = { { id = "team" } } })
	ui.click_button(app, "Add a repository")
	app:assert_route("Setup(Repos)")
	click_setup_cancel(app)
	app:assert_route("Repositories")
end)

t.screen("removed clone destination cannot become a new project", function(app)
	app:desktop()
	app:open("repositories")
	app:seed_catalog({ pull_requests = true, projects = { { id = "project-7" } } })
	ui.click_button(app, "Add a repository")
	app:host_update({ Setup = { Repos = {
		{ name = "team/lib", description = "Library", branch = "main", selected = true },
	} } })
	app:seed_catalog({ pull_requests = true, projects = { { id = "project-8" } } })
	app:take_events()
	local clone_btn = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.text, 1, 6) == "Clone " then
			clone_btn = el
			break
		end
	end
	if clone_btn ~= nil then
		app:click(clone_btn.id)
	end
	t.equal(#app:take_events(), 0)
	click_setup_cancel(app)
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
		ui.assert_not_text(app, "obsoleted move")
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
		ui.assert_not_hittable(app, "Update")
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
		ui.assert_not_hittable(app, "Move to Gamma team")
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
	ui.assert_not_hittable(app, "Update")
end)
