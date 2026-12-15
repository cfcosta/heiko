local t = require("heiko").test
local ui = require("ui")

local click = ui.click

local function search(app, text)
	ui.click_button(app, "Search")
	app:type(text)
	app:key("enter")
end

local function palette_button(app, label, detail)
	local elements = app:elements()
	local in_palette = false
	for i, el in ipairs(elements) do
		if el.id == "search-palette-dialog" then
			in_palette = true
		elseif in_palette and el.kind == "button" and el.text == label then
			if detail == nil then
				return el
			end
			for j = i + 1, math.min(#elements, i + 4) do
				if elements[j].kind == "button" then break end
				if elements[j].text == detail then
					return el
				end
			end
		end
	end
	return nil
end

local function click_issue(app, issue_id, min_x)
	local elements = app:elements()
	local meta_idx = nil
	for i, el in ipairs(elements) do
		if (min_x == nil or el.x >= min_x) and string.sub(el.text, 1, #issue_id) == issue_id then
			meta_idx = i
			break
		end
	end
	assert(meta_idx ~= nil, "missing issue " .. issue_id)
	for i = meta_idx + 1, #elements do
		local el = elements[i]
		if el.kind == "button" and (min_x == nil or el.x >= min_x) then
			click(app, el.id)
			return el
		end
	end
	error("missing button for issue " .. issue_id)
end

local commands = ui.events

local function both(name, check)
	for _, mode in ipairs({ "desktop", "phone" }) do
		local min_x = mode == "desktop" and 244 or nil
		t.screen(name .. " on " .. mode, function(app)
			app[mode](app)
			app:open("inbox")
			check(app, min_x)
		end)
	end
end

both("#135 filtering reveals the newly active result", function(app)
	ui.click_button(app, "Search")
	for _ = 1, 22 do app:key("down") end
	app:type("a")
	local models = assert(palette_button(app, "Models and accounts"), "missing Models search result")
	app:assert_hittable(models.id)
	app:key("enter")
	app:assert_route("Models")
end)

both("#136 every other project is a move destination", function(app, min_x)
	search(app, "repositories")
	ui.click_button(app, "heiko-agent", min_x)
	ui.click_button(app, "Move to project", min_x)
	for _, project in ipairs({ "docbert", "homelab" }) do
		assert(ui.find_button(app, "Move to " .. project, min_x) ~= nil, "missing Move to " .. project)
	end
end)

both("#137 clone targets the selected project", function(app, min_x)
	search(app, "repositories")
	ui.click_button(app, "Add a repository", min_x)
	app:host_update({ Setup = { Repos = {
		{ name = "team/lib", description = "Library", branch = "main", selected = true },
	} } })
	app:take_events()
	local clone_btn = assert(
		ui.find_element(app, function(el)
			return el.kind == "button" and string.sub(el.text, 1, 5) == "Clone"
		end),
		"missing Clone button"
	)
	click(app, clone_btn.id)
	local clones = commands(app, "CloneRepos")
	t.equal(#clones, 1)
	t.equal(clones[1].repos, { "team/lib" })
	t.equal(clones[1].into, { Project = "heiko-agent" })
end)

both("#138 search cannot trap an existing workspace in onboarding", function(app)
	local origin = app:route()
	search(app, "setup")
	app:key("escape")
	app:assert_route(origin)
	local search_btn = assert(ui.find_button(app, "Search"), "missing Search button")
	app:assert_hittable(search_btn.id)
end)

both("#139 a second tap before acknowledgment cannot launch another run", function(app, min_x)
	search(app, "issues")
	click_issue(app, "is-14cd", min_x)
	app:take_events()
	local button = assert(ui.find_button(app, "Start run", min_x), "missing Start run button")
	click(app, button.id)
	app:click_xy(button.x + button.w / 2, button.y + button.h / 2)
	local starts = commands(app, "NewRun")
	t.equal(#starts, 1)
	t.equal(starts[1].project, "heiko-agent")
	t.equal(starts[1].issue, "is-14cd")
	t.equal(type(starts[1].request), "string")
end)

both("#140 issue detail restores list view", function(app, min_x)
	search(app, "issues")
	ui.click_button(app, "List", min_x)
	app:assert_route("Issues { view: List, column: None, filters: {} }")
	local origin = app:route()
	click_issue(app, "is-14cd", min_x)
	ui.click_button(app, "← Issues", min_x)
	app:assert_route(origin)
end)

for _, plugin in ipairs({ "workspace", "heiko-sqlite" }) do
	t.screen("#141 native status never pretends to disable " .. plugin, function(app)
		app:desktop()
		app:open("plugins")
		app:assert_text(plugin)
		local toggle = ui.find_button(app, "Disable " .. plugin, 244)
			or ui.find_button(app, "Enable " .. plugin, 244)
		if toggle then
			app:take_events()
			click(app, toggle.id)
			t.equal(ui.find_button(app, toggle.text, 244) ~= nil, true, "mandatory component status must be read-only")
			t.equal(#commands(app, "PluginAct"), 0)
		end
	end)
end

for _, offline in ipairs({ true, false }) do
	t.screen("#142 local folder entry with forge offline=" .. tostring(offline), function(app)
		app:desktop()
		app:open("inbox")
		search(app, "repositories")
		local local_btn = assert(ui.find_button(app, "Add local folder", 244), "missing Add local folder button")
		app:assert_hittable(local_btn.id)
		ui.click_button(app, "Add a repository", 244)
		if offline then
			app:host_update({ Setup = { ReposFailed = "offline" } })
			local retry_btn = assert(ui.find_button(app, "Try again"), "missing Try again button")
			app:assert_visible(retry_btn.id)
		else
			app:host_update({ Setup = { Repos = {
				{ name = "org/lib", description = "Demo", branch = "main", selected = false },
			} } })
			local repo_btn = assert(ui.find_button(app, "org/lib"), "missing org/lib button")
			app:assert_visible(repo_btn.id)
		end
	end)
end

both("#143 repository search retargets Remove", function(app, min_x)
	search(app, "repositories")
	ui.click_button(app, "heiko-agent", min_x)
	local remove_btn = assert(ui.find_button(app, "Remove", min_x), "missing Remove button")
	app:assert_hittable(remove_btn.id)
	ui.click_button(app, "Search")
	app:type("docbert")
	local docbert = assert(palette_button(app, "docbert", "repo"), "missing docbert repository search result")
	click(app, docbert.id)
	app:assert_route("Repositories")
	app:take_events()
	ui.click_button(app, "Remove", min_x)
	local removes = commands(app, "RemoveRepo")
	t.equal(#removes, 1)
	t.equal(removes[1].repo, "docbert")
	t.equal(removes[1].scope.owner, "docbert")
	t.equal(removes[1].scope.repository, "docbert")
	t.equal(type(removes[1].scope.request), "string")
end)
