local fixtures = require("fixtures")
local t = require("heiko").test
local ui = require("ui")
local click_search_result = ui.click_search_result
local g = t.gen

local click = ui.click

local function launch(app, project, prompt)
	click(app, "composer-submit")
	local sent = ui.events(app, "NewRun")
	t.equal(#sent, 1)
	t.equal(sent[1].project, project)
	t.equal(sent[1].prompt, prompt)
	return sent[1].request
end

local function click_list_item(app, id_suffix, label)
	local elements = app:elements()
	for i, el in ipairs(elements) do
		if el.kind == "listitem" and string.sub(el.id, -#id_suffix) == id_suffix then
			for j = i + 1, #elements do
				local child = elements[j]
				if child.kind == "listitem" then break end
				if child.kind == "button" and (label == nil or child.text == label) then
					app:assert_hittable(child.id)
					app:click(child.id)
					return
				end
			end
		end
	end
	error("missing list item ending in " .. id_suffix)
end

local function click_button_with_context(app, label, context_prefix, min_x)
	local elements = app:elements()
	for i, el in ipairs(elements) do
		if el.kind == "button" and el.text == label and (min_x == nil or el.x >= min_x) then
			-- On phones the row's action precedes its workspace caption.
			for j = i + 1, #elements do
				local child = elements[j]
				if child.kind == "button" and child.text ~= "Stop" and child.text ~= "Close" then break end
				if child.kind == "text" and string.sub(child.text, 1, #context_prefix) == context_prefix then
					app:assert_hittable(el.id)
					app:click(el.id)
					return
				end
			end
		end
	end
	error("missing button " .. label .. " with context " .. context_prefix)
end

local function enter(app, phone, via)
	if phone then
		if via == "active" then app:resize(390, 1200) else app:phone() end
	else
		app:desktop()
	end
	local screens = { sidebar = "inbox", search = "new-run", recent = "new-run" }
	app:open(screens[via] or via)
	local min_x = (not phone) and 244 or nil
	if via == "search" then
		ui.click_button(app, "Search")
		app:type("docbert-main")
		click_search_result(app, "main")
	elseif via == "sidebar" then
		-- Sidebar is project-scoped in the Luau root; switch to docbert first.
		if phone then
			ui.click_button(app, "More")
			ui.click_button(app, "docbert")
			ui.click_button(app, "More")
		else
			ui.click_button(app, "docbert")
		end
		ui.click_button(app, "main")
	elseif via == "history" then
		-- History is project-scoped in the Luau root; switch to docbert first.
		if phone then
			ui.click_button(app, "Search")
			app:type("docbert")
			click_search_result(app, "docbert")
			app:open("history")
		else
			ui.click_button(app, "docbert")
			ui.click_button(app, "History")
		end
		click_list_item(app, "docbert-main", "main")
	elseif via == "active" then
		click_button_with_context(app, "main", "docbert", min_x)
	else
		-- Recent runs are scoped to the selected workspace. Both docbert
		-- and homelab have a run titled "main".
		if phone then
			ui.click_button(app, "Search")
			app:type("docbert")
			click_search_result(app, "docbert")
		else
			ui.click_button(app, "docbert")
		end
		ui.click_button(app, "New run")
		app:assert_route("NewRun")
		t.equal(ui.has_text(app, "Recent runs", min_x), true, "New run lists recent runs")
		ui.click_button(app, "main", min_x)
	end
	app:assert_route('Run(RunId("docbert-main"))')
	ui.click_button(app, "New run")
	app:assert_route("NewRun")
end

for _, via in ipairs({ "history", "active", "recent", "sidebar", "search" }) do
	for _, mode in ipairs({ "desktop", "phone" }) do
		t.screen(mode .. " workflow inherits run project via " .. via, function(app)
			enter(app, mode == "phone", via)
			click(app, "composer-input")
			app:type("doc work")
			launch(app, fixtures.scope("docbert"), "doc work")
		end)
	end
end

t.screen_property("run entry workflow isolates a failed launch while typing in another project", function(draw, app)
	local phone = draw(g.booleans())
	local via = draw(g.sampled_from({ "history", "active", "recent", "sidebar", "search" }))
	local resize = draw(g.booleans())
	enter(app, phone, via)
	click(app, "composer-input")
	app:type("doc work")
	local id = launch(app, fixtures.scope("docbert"), "doc work")
	ui.click_button(app, "Search")
	app:type("Personal")
	click_search_result(app, "Personal")
	if resize then
		phone = not phone
		if phone then app:phone() else app:desktop() end
	end
	ui.click_button(app, "New run")
	click(app, "composer-input")
	app:type("second")
	app:host_update({ LaunchFailed = { request = id, error = "offline" } })
	app:assert_route("NewRun")
	app:type(" task")
	local other = launch(app, "personal", "second task")
	t.equal(id ~= other, true)
end, { cases = 12 })
