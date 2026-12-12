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
