local fixtures = require("fixtures")
-- Drive the real chooser callback with synthetic paths. No filesystem
-- import is made by the scripted host.
local t = require("heiko").test
local ui = require("ui")
local g = t.gen
local button = "Add local folder"

local function choose(app)
	app:assert_hittable(button)
	app:click(button)
	t.equal(#app:take_events(), 0)
	ui.assert_not_hittable(app, button)
end

local function import(app, folder)
	app:resolve_file_dialog(folder)
	local events = app:take_events()
	t.equal(#events, 1)
	local ask = events[1].AddLocalRepo
	t.equal(ask.owner, nil)
	t.equal(ask.folder, folder)
	t.equal(type(ask.request), "string")
	t.equal(#ask.request, 36)
	app:assert_text("Adding local repository…")
	ui.assert_not_hittable(app, button)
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
	if draw(g.booleans()) then
		app:assert_hittable("docbert")
		app:click("docbert")
		app:click("More")
		app:assert_hittable("Repositories")
		app:click("Repositories")
		t.equal(#app:take_events(), 0)
	end
	local first = import(app, "/tmp/local checkout")
	reply(app, "00000000-0000-4000-8000-000000000007", "Added")
	app:assert_text("Adding local repository…")
	reply(app, first, "Failed")
	app:assert_text("Could not add local folder.")
	choose(app)
	local folder = draw(g.sampled_from({ "/tmp/local checkout", "/tmp/one-two", "/tmp/ação" }))
	local retry = import(app, folder)
	t.equal(first ~= retry, true)
	if draw(g.booleans()) then
		app:phone()
		app:desktop()
	end
	reply(app, first, draw(g.sampled_from({ "Failed", "Added" })))
	app:assert_text("Adding local repository…")
	reply(app, retry, "Added")
	app:assert_text("Local repository added")
	reply(app, retry, "Failed")
	app:assert_text("Local repository added")
	app:assert_hittable(button)
end, { cases = 12 })

t.screen("local repository workflow survives a catalog replacement during the chooser", function(app)
	app:desktop()
	app:open("repositories")
	app:take_events()
	choose(app)
	app:seed_catalog({ owners = fixtures.owners({ { id = fixtures.scope("beta"), name = "heiko-agent" } }) })
	app:take_events()
	local attempt = import(app, "/tmp/local checkout")
	reply(app, attempt, "Added")
	app:assert_text("Local repository added")
	app:assert_hittable(button)
end)

local third_owners = {
	{id = fixtures.scope("alpha"), name = "Alpha team"},
	{id = fixtures.scope("beta"), name = "Beta team"},
	{id = fixtures.scope("gamma"), name = "Gamma team"},
}

local function third_owner(app, phone)
	if phone then app:phone() else app:desktop() end
	app:seed_catalog({owners = fixtures.owners(third_owners), pull_requests = true})
	app:open("client-repository-add-third")
	t.equal(app:root().owner.package, "heiko-default-root")
	app:take_events()
end

local click = ui.click

t.screen("client_repository_add keeps native paths private and correlates retries", function(app)
	third_owner(app, false)
	if app:root().platform == "phone" then
		ui.assert_not_hittable(app, "Add local folder")
		return
	end
	click(app, "Add local folder")
	app:assert_text("Choosing a folder…")
	app:resolve_file_dialog(nil)
	t.equal(#app:take_events(), 0)

	local path = "/tmp/selected private checkout"
	local function attempt()
		click(app, "Add local folder")
		ui.assert_not_hittable(app, "Add local folder")
		local id = import(app, path)
		ui.assert_not_text(app, path)
		return id
	end
	local first = attempt()
	reply(app, first, "Failed")
	app:assert_text("Could not add local folder.")
	ui.assert_not_text(app, path)
	local second = attempt()
	t.equal(first == second, false)
	reply(app, first, "Added")
	app:assert_text("Adding local repository…")
	reply(app, second, "Added")
	app:assert_text("Local repository added")
	reply(app, second, "Failed")
	app:assert_text("Local repository added")
end)

t.screen("client_repository_add drops the reply to a revoked native chooser", function(app)
	third_owner(app, false)
	if app:root().platform == "phone" then
		ui.assert_not_hittable(app, "Add local folder")
		return
	end
	click(app, "Add local folder")
	app:open("client-repository-add-revoke")
	app:resolve_file_dialog("/tmp/revoked")
	t.equal(#app:take_events(), 0)
	app:assert_text("Folder access is no longer available.")
	ui.assert_not_hittable(app, "Add local folder")
end)

for _, phone in ipairs({false, true}) do
	t.screen("client_repository_add correlates forge retries and Back at " .. (if phone then "phone" else "desktop") .. " width", function(app)
		third_owner(app, phone)
		if phone then ui.assert_not_hittable(app, "Add local folder") end
		click(app, "Add a repository")
		app:assert_route("Setup(Repos)")
		app:assert_text("Add a repository")
		t.equal(app:take_events(), {"RefreshRepos"})
		app:host_update({Setup = {Repos = {
			{name = "team/client-lib", branch = "trunk", description = "Client library"},
		}}})
		click(app, "team/client-lib")
		click(app, "Clone 1 repository")
		local checkout = require("checkout")
		local first = checkout.requests(app, {"team/client-lib"})["team/client-lib"]
		app:assert_route("Setup(Cloning)")
		app:assert_text("Fetching…")
		checkout.complete(app, first, "Failed")
		click(app, "Retry clone")
		local retry = checkout.requests(app, {"team/client-lib"})["team/client-lib"]
		t.equal(first == retry, false)
		checkout.complete(app, first, "Added")
		app:assert_text("Fetching…")
		click(app, "Back to repositories")
		checkout.complete(app, retry, "Failed")
		app:assert_route("Repositories")
		t.equal(#app:take_events(), 0)
		click(app, "Add a repository")
		app:assert_route("Setup(Repos)")
		checkout.complete(app, retry, "Added")
		app:assert_route("Setup(Repos)")
		ui.assert_not_hittable(app, "Retry clone")
	end)
end
