-- Reproductions for open UI issues. Run explicitly with heiko-plugin test audits/ui.
-- Each assertion describes the desired behavior. Move it to tests/ui with the fix.
local t = require("heiko").test

local function click(app, id)
	app:assert_hittable(id)
	app:click(id)
end

local function search(app, text)
	click(app, "btn-search")
	app:type(text)
	app:key("enter")
end

local function element(app, id)
	for _, el in ipairs(app:elements()) do
		if el.id == id then return el end
	end
	return nil
end

local function commands(app, kind)
	local found = {}
	for _, ev in ipairs(app:take_events()) do
		if type(ev) == "table" and ev[kind] then table.insert(found, ev[kind]) end
	end
	return found
end

local function both(name, check)
	for _, mode in ipairs({ "desktop", "phone" }) do
		t.screen(name .. " on " .. mode, function(app)
			app[mode](app)
			app:open("inbox")
			check(app)
		end)
	end
end

both("#135 filtering reveals the newly active result", function(app)
	click(app, "btn-search")
	for _ = 1, 22 do app:key("down") end
	app:type("a")
	app:assert_hittable("search-route-models")
	app:key("enter")
	app:assert_route("Models")
end)

both("#136 every other project is a move destination", function(app)
	search(app, "repositories")
	click(app, "repo-heiko-agent")
	for _, project in ipairs({ "docbert", "homelab" }) do
		app:assert_present("repo-move-heiko-agent-" .. project)
	end
end)

both("#137 clone targets the selected project", function(app)
	search(app, "repositories")
	click(app, "add-repository")
	app:host_update({ Setup = { Repos = {
		{ name = "team/lib", description = "Library", branch = "main", selected = true },
	} } })
	app:take_events()
	click(app, "clone")
	t.equal(commands(app, "CloneRepos"), { { repos = { "team/lib" }, into = { Project = "heiko-agent" } } })
end)

both("#138 search cannot trap an existing workspace in onboarding", function(app)
	local origin = app:route()
	search(app, "setup")
	app:key("escape")
	app:assert_route(origin)
	app:assert_hittable("btn-search")
end)

both("#139 a second tap before acknowledgment cannot launch another run", function(app)
	search(app, "issues")
	click(app, "issue-is-14cd")
	app:take_events()
	local button = element(app, "issue-start-run")
	click(app, "issue-start-run")
	app:click_xy(button.x + button.w / 2, button.y + button.h / 2)
	local starts = commands(app, "NewRun")
	t.equal(#starts, 1)
	t.equal(starts[1].project, "heiko-agent")
	t.equal(starts[1].issue, "is-14cd")
	t.equal(type(starts[1].request), "string")
end)

both("#140 issue detail restores list view", function(app)
	search(app, "issues")
	click(app, "issues-view-list")
	app:assert_route("Issues { view: List, column: None, filters: {} }")
	local origin = app:route()
	click(app, "issue-is-14cd")
	click(app, "issue-back-btn")
	app:assert_route(origin)
end)

for _, plugin in ipairs({ "workspace", "heiko-sqlite" }) do
	t.screen("#141 native status never pretends to disable " .. plugin, function(app)
		app:desktop()
		app:open("plugins")
		local id = "plugin-toggle-" .. plugin
		app:assert_visible("plugin-" .. plugin)
		local toggle = element(app, id)
		if toggle and toggle.kind == "button" then
			app:take_events()
			click(app, id)
			t.equal(element(app, id).text, toggle.text, "mandatory component status must be read-only")
			t.equal(#commands(app, "PluginAct"), 0)
		end
	end)
end

for _, offline in ipairs({ true, false }) do
	t.screen("#142 local folder entry with forge offline=" .. tostring(offline), function(app)
		app:desktop()
		app:open("inbox")
		click(app, "nav-repositories")
		click(app, "add-repository")
		if offline then
			app:host_update({ Setup = { ReposFailed = "offline" } })
			app:assert_visible("Try again")
		else
			app:host_update({ Setup = { Repos = {
				{ name = "org/lib", description = "Demo", branch = "main", selected = false },
			} } })
			app:assert_visible("setup-repo-0")
		end
		-- Proposed accessible name for the missing action.
		app:assert_hittable("Add local folder")
	end)
end

both("#143 repository search retargets Remove", function(app)
	search(app, "repositories")
	click(app, "repo-heiko-agent")
	app:assert_hittable("repo-remove-heiko-agent")
	click(app, "btn-search")
	app:type("docbert")
	click(app, "search-repo-docbert")
	app:assert_route("Repositories")
	app:take_events()
	click(app, "Remove")
	t.equal(commands(app, "RemoveRepo"), { { repo = "docbert" } })
end)
