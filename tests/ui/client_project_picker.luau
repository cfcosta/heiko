local heiko = require("heiko")
local t = heiko.test

local function choices(app, label)
	local ids = {}
	for _, el in app:elements() do
		if el.kind == "button" and el.text == label and string.sub(el.id, 1, 7) == "client-" then
			table.insert(ids, el.id)
		end
	end
	return ids
end

local function press(app, label)
	local ids = choices(app, label)
	t.equal(#ids, 1, label)
	app:click(ids[1])
end

local function ensure_picker(app)
	if #choices(app, "Add project") == 0 then
		press(app, "More")
	end
end

local function add_project(app)
	ensure_picker(app)
	press(app, "Add project")
end

local function creates(app)
	local result = {}
	for _, event in app:events() do
		if event.CreateProject then
			table.insert(result, event.CreateProject)
		end
	end
	return result
end

t.screen("client_project_picker switches exact equal names and correlates rejection and retry", function(app)
	app:open("client-project-picker-ready")
	ensure_picker(app)
	local same_names = choices(app, "Shared project")
	t.equal(#same_names, 2)
	assert(same_names[1] ~= same_names[2])
	app:take_events()
	app:click(same_names[2])
	local switch_events = app:take_events()
	t.equal(#switch_events, 1)
	assert(table.find(switch_events[1].OpenProjects, "picker-two"))
	local route = app:route()

	add_project(app)
	app:assert_visible("client-project-create-name")
	app:click("client-project-create-name")
	app:type("  Work notes")
	app:open("client-project-picker-reverse")
	press(app, "Create project")
	local requests = creates(app)
	t.equal(#requests, 1)
	t.equal(requests[1].name, "Work notes")
	assert(#requests[1].request == 36)
	app:assert_visible("Creating project…")

	app:open("client-project-picker-reject")
	app:assert_visible("Could not create the project. Try again.")
	app:click("client-project-create-name")
	app:type(" revised")
	press(app, "Create project")
	requests = creates(app)
	t.equal(#requests, 2)
	t.equal(requests[2].name, "Work notes revised")
	assert(requests[1].request ~= requests[2].request)
	app:open("client-project-picker-old-reply")
	app:assert_visible("Creating project…")
	app:open("client-project-picker-accept")
	t.equal(app:route(), route)
	t.equal(#creates(app), 2)
	app:assert_visible("Renamed project")
	t.equal(#choices(app, "Create project"), 0)
	t.equal(app:root().owner.package, "heiko-default-root")
end)

t.screen("client_project_picker preserves the draft on cancel and refuses offline submission", function(app)
	app:open("client-project-picker-ready")
	app:take_events()
	add_project(app)
	app:click("client-project-create-name")
	app:type("Keep this draft")
	press(app, "Cancel")
	t.equal(#creates(app), 0)
	add_project(app)
	app:open("client-project-picker-offline")
	app:assert_visible("Connect to your computer to create a project.")
	press(app, "Create project")
	t.equal(#creates(app), 0)
	app:open("client-project-picker-online")
	press(app, "Create project")
	local requests = creates(app)
	t.equal(#requests, 1)
	t.equal(requests[1].name, "Keep this draft")
end)

t.screen("client_project_picker rejects the old request after the active project disappears", function(app)
	app:open("client-project-picker-ready")
	app:take_events()
	add_project(app)
	app:click("client-project-create-name")
	app:type("First project draft")
	app:key("Enter")
	t.equal(#creates(app), 1)

	app:open("client-project-picker-remove-active")
	t.equal(#choices(app, "Create project"), 0)
	add_project(app)
	app:click("client-project-create-name")
	app:type("Second project draft")
	app:open("client-project-picker-old-reply")
	press(app, "Create project")
	local requests = creates(app)
	t.equal(#requests, 2)
	t.equal(requests[2].name, "Second project draft")
end)
