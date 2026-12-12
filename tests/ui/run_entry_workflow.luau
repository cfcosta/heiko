local t = require("heiko").test
local g = t.gen

local function click(app, id)
	app:assert_hittable(id)
	app:click(id)
end

local function launch(app, project, prompt)
	click(app, "composer-submit")
	local sent = {}
	for _, e in ipairs(app:take_events()) do
		if e.NewRun then table.insert(sent, e.NewRun) end
	end
	t.equal(#sent, 1)
	t.equal(sent[1].project, project)
	t.equal(sent[1].prompt, prompt)
	return sent[1].request
end

local function enter(app, phone, via)
	if phone then app:phone() else app:desktop() end
	local screens = { sidebar = "inbox", search = "new-run", recent = "new-run" }
	app:open(screens[via] or via)
	if via == "search" then
		click(app, "btn-search")
		app:type("docbert-main")
		click(app, "search-run-docbert-main")
	elseif via == "sidebar" then
		if phone then click(app, "tab-more") end
		click(app, (phone and "drawer-" or "") .. "nav-run-docbert-main")
	else
		click(app, via .. "-run-docbert-main")
	end
	app:assert_route('Run(RunId("docbert-main"))')
	click(app, phone and "phone-new-run-btn" or "nav-new-run")
	app:assert_route("NewRun")
end

for _, via in ipairs({ "history", "active", "recent", "sidebar", "search" }) do
	for _, mode in ipairs({ "desktop", "phone" }) do
		t.screen(mode .. " workflow inherits run project via " .. via, function(app)
			enter(app, mode == "phone", via)
			click(app, "composer-input")
			app:type("doc work")
			launch(app, "docbert", "doc work")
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
	local id = launch(app, "docbert", "doc work")
	click(app, "btn-search")
	app:type("heiko-agent")
	click(app, "search-project-heiko-agent")
	if resize then
		phone = not phone
		if phone then app:phone() else app:desktop() end
	end
	click(app, phone and "phone-new-run-btn" or "nav-new-run")
	click(app, "composer-input")
	app:type("second")
	app:host_update({ LaunchFailed = { request = id, error = "offline" } })
	app:assert_route("NewRun")
	app:type(" task")
	local other = launch(app, "heiko-agent", "second task")
	t.equal(id ~= other, true)
end, { cases = 12 })
