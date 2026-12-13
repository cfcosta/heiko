-- Drive the real chooser callback with synthetic paths. No filesystem
-- import is made by the scripted host.
local t = require("heiko").test
local g = t.gen
local button = "add-local-folder"

local function choose(app)
	app:assert_hittable(button)
	app:click(button)
	t.equal(#app:take_events(), 0)
	t.equal(pcall(function() app:assert_hittable(button) end), false)
end

local function import(app, folder, project)
	app:resolve_file_dialog(folder)
	local events = app:take_events()
	t.equal(#events, 1)
	local ask = events[1].AddLocalRepo
	t.equal(ask.project, project)
	t.equal(ask.folder, folder)
	t.equal(type(ask.request), "string")
	t.equal(#ask.request > 0, true)
	app:assert_text("Adding local repository…")
	t.equal(pcall(function() app:assert_hittable(button) end), false)
	return ask.request
end

local function reply(app, request, result)
	app:host_update({ Setup = { LocalRepoAdded = { request = request, result = result } } })
	app:assert_route("Repositories")
	app:assert_layout_clean()
	t.equal(#app:take_events(), 0)
end

t.screen_property("local repository workflow binds chooser, failed imports and retries to their request", function(draw, app)
	app:desktop()
	app:open(draw(g.sampled_from({ "repositories", "repository-open" })))
	app:take_events()
	choose(app)
	app:resolve_file_dialog(nil)
	t.equal(#app:take_events(), 0)
	choose(app)
	local second = "heiko-agent"
	if draw(g.booleans()) then
		app:assert_hittable("project-docbert")
		app:click("project-docbert")
		app:assert_hittable("nav-repositories")
		app:click("nav-repositories")
		t.equal(app:take_events(), { { OpenProjects = { "heiko-agent", "docbert" } } })
		second = "docbert"
	end
	local first = import(app, "/tmp/local checkout", "heiko-agent")
	reply(app, "unrelated", { Ok = "other" })
	app:assert_text("Adding local repository…")
	reply(app, first, { Err = "offline" })
	app:assert_text("Could not add local folder: offline")
	choose(app)
	local folder = draw(g.sampled_from({ "/tmp/local checkout", "/tmp/one-two", "/tmp/ação" }))
	local retry = import(app, folder, second)
	t.equal(first ~= retry, true)
	if draw(g.booleans()) then
		app:phone()
		app:desktop()
	end
	reply(app, first, draw(g.sampled_from({ { Err = "old error" }, { Ok = "old repo" } })))
	app:assert_text("Adding local repository…")
	reply(app, retry, { Ok = "current" })
	app:assert_text("Added current")
	reply(app, retry, { Err = "late duplicate" })
	app:assert_text("Added current")
	app:assert_hittable(button)
end, { cases = 12 })

t.screen("local repository workflow rejects a destination removed during the chooser", function(app)
	app:desktop()
	app:open("repositories")
	app:take_events()
	choose(app)
	app:seed_catalog({ projects = { { id = "replacement", name = "heiko-agent" } } })
	app:take_events()
	app:resolve_file_dialog("/tmp/local checkout")
	t.equal(#app:take_events(), 0)
	app:assert_text("The destination project is no longer listed.")
	app:assert_hittable(button)
end)

local third_projects = {
	{id = "team-alpha", name = "Alpha team"},
	{id = "team-beta", name = "Beta team"},
	{id = "team-gamma", name = "Gamma team"},
}

local function third_project(app, phone)
	if phone then app:phone() else app:desktop() end
	app:seed_catalog({projects = third_projects, pull_requests = true})
	app:open("client-repository-add-third")
	app:assert_text("Adding to Gamma team")
	t.equal(app:root().owner.package, "heiko-default-root")
	app:take_events()
end

local function click(app, text)
	app:assert_hittable(text)
	app:click(text)
end

t.screen("client_repository_add native chooser freezes its third-project destination and correlates retries", function(app)
	third_project(app, false)
	if app:root().platform == "phone" then
		t.equal(pcall(function() app:assert_hittable("Add local folder") end), false)
		return
	end
	click(app, "Add local folder")
	app:assert_text("Choosing a folder…")
	app:resolve_file_dialog(nil)
	t.equal(#app:take_events(), 0)

	local path = "/tmp/selected private checkout"
	local function attempt()
		click(app, "Add local folder")
		t.equal(pcall(function() app:assert_hittable("Add local folder") end), false)
		app:resolve_file_dialog(path)
		local events = app:take_events()
		t.equal(#events, 1)
		local request = assert(events[1].AddLocalRepo)
		t.equal(request.folder, path)
		t.equal(request.project, "team-gamma")
		t.equal(type(request.request), "string")
		app:assert_text("Adding local repository…")
		return request.request
	end
	local first = attempt()
	reply(app, first, {Err = "could not import " .. path})
	app:assert_text("Could not add local folder.")
	t.equal(pcall(function() app:assert_text(path) end), false)
	local second = attempt()
	t.equal(first == second, false)
	reply(app, first, {Ok = "old attempt"})
	app:assert_text("Adding local repository…")
	reply(app, second, {Ok = "current repository"})
	app:assert_text("Local repository added")
	app:assert_text("Adding to Gamma team")
	reply(app, second, {Err = "late duplicate"})
	app:assert_text("Local repository added")
end)

t.screen("client_repository_add refuses a missing destination and revoked native chooser", function(app)
	third_project(app, false)
	if app:root().platform == "phone" then
		t.equal(pcall(function() app:assert_hittable("Add local folder") end), false)
		return
	end
	click(app, "Add local folder")
	app:seed_catalog({projects = {
		{ id = "replacement", name = "Gamma team" },
	}, pull_requests = true})
	app:take_events()
	app:resolve_file_dialog("/tmp/destination removed")
	t.equal(#app:take_events(), 0)
	app:assert_text("The destination project is no longer listed.")
	click(app, "Add local folder")
	app:open("client-repository-add-revoke")
	app:resolve_file_dialog("/tmp/revoked")
	t.equal(#app:take_events(), 0)
	app:assert_text("Folder access is no longer available.")
	t.equal(pcall(function() app:assert_hittable("Add local folder") end), false)
end)

for _, phone in ipairs({false, true}) do
	t.screen("client_repository_add correlates forge retries and Back at " .. (if phone then "phone" else "desktop") .. " width", function(app)
		third_project(app, phone)
		if phone then t.equal(pcall(function() app:assert_hittable("Add local folder") end), false) end
		click(app, "Add a repository")
		app:assert_route("Setup(Repos)")
		app:assert_text("Add a repository to Gamma team")
		t.equal(app:take_events(), {"RefreshRepos"})
		app:host_update({Setup = {Repos = {
			{name = "team/client-lib", branch = "trunk", description = "Client library", selected = false, remote = "https://example.invalid/team/client-lib"},
		}}})
		click(app, "team/client-lib")
		click(app, "Clone 1 repository")
		local events = app:take_events()
		t.equal(#events, 1)
		local first = assert(events[1].CloneRepos)
		t.equal(first.repos, {"team/client-lib"})
		t.equal(first.into, {Project = "team-gamma"})
		t.equal(type(first.request), "string")
		app:assert_text("Adding to Gamma team")
		app:assert_text("Cloning 0%")
		local function publish(project, request, state, id)
			app:host_update({Setup = {CloneForProject = {
				project = project, request = request,
				clone = {name = "team/client-lib", state = state, id = id},
			}}})
		end
		publish("team-beta", first.request, {Failed = "wrong project"})
		app:assert_text("Cloning 0%")
		publish("team-gamma", first.request, {Failed = "offline"})
		app:assert_text("Could not clone repository.")
		click(app, "Retry team/client-lib")
		events = app:take_events()
		t.equal(#events, 1)
		local retry = assert(events[1].CloneRepos)
		t.equal(retry.into, first.into)
		t.equal(retry.repos, first.repos)
		t.equal(retry.request == first.request, false)
		publish("team-gamma", first.request, {Failed = "old reply"})
		publish("team-gamma", retry.request, "Ready", "client-lib-id")
		app:assert_text("Cloning 0%")
		t.equal(#app:take_events(), 0)
		if phone then
			app:host_update({Repo = {
				project = {id = "team-gamma", name = "Gamma team", repos = {"client-lib-id"}},
				repo = {id = "client-lib-id", project = "team-gamma", name = "client-lib", path = ""},
			}})
			publish("team-gamma", retry.request, "Ready", "client-lib-id")
			app:assert_hittable("client-lib")
		else
			click(app, "Back to repositories")
			publish("team-gamma", retry.request, {Failed = "late after Back"})
		end
		app:assert_route("Repositories")
		app:assert_text("Adding to Gamma team")
		app:assert_layout_clean()
	end)
end

t.screen("client_repository_add rejects clone completion after the original project disappears", function(app)
	third_project(app, true)
	click(app, "Add a repository")
	app:take_events()
	app:host_update({Setup = {Repos = {{name = "team/client-lib", branch = "main", description = "", selected = false}}}})
	click(app, "team/client-lib")
	click(app, "Clone 1 repository")
	local batch = assert(app:take_events()[1].CloneRepos)
	app:seed_catalog({projects = {third_projects[1], third_projects[2]}, pull_requests = true})
	app:host_update({Setup = {CloneForProject = {
		project = "team-gamma", request = batch.request,
		clone = {name = "team/client-lib", state = "Ready", id = "work"},
	}}})
	app:assert_route("Setup(Repos)")
	app:assert_text("The destination project is no longer listed.")
	t.equal(#app:take_events(), 0)
	t.equal(pcall(function() app:assert_hittable("Retry team/client-lib") end), false)
	click(app, "Back to repositories")
	app:assert_route("Repositories")
end)
