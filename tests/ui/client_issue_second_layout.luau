local t = require("heiko").test

local function element(app, kind, label)
	for _, item in app:elements() do
		if item.kind == kind and item.text == label then return item end
	end
end

local function click(app, label)
	local id = assert(element(app, "button", label), "missing " .. label).id
	app:assert_hittable(id)
	app:click(id)
end

local function verify_owner(app, package)
	local root = app:root()
	assert(root.kind == "luau" and root.owner.package == package and #root.digest == 64)
	assert(not root.body_adapter)
end

local function open_editor(app, sheet)
	app:issue_form("go", {project = "edit-work", issue = "42"})
	app:click("issue-edit")
	assert(app:issue_form("refresh"))
	if sheet then click(app, "Open issue sheet") end
	verify_owner(app, if sheet then "client-issue-sheet" else "heiko-default-root")
end

local function take_save(app, label)
	click(app, label)
	local requests = app:issue_form("take")
	assert(#requests == 1)
	return requests[1]
end

t.screen("client_issue_second_layout submits an equivalent shared version through each owner", function(app)
	app:issue_form("init")
	open_editor(app, false)
	local title = app:issue_form("field", {label = "Title"})
	app:click(title)
	for _ = 1, #"edit-work title 42" do app:key("right") end
	app:type(" changed")
	local inline = assert(element(app, "textbox", "edit-work title 42 changed"))
	local first = take_save(app, "Save")
	assert(app:issue_form("reject", {id = first.id}))

	app:issue_form("layout", {name = "sheet"})
	click(app, "Open issue sheet")
	verify_owner(app, "client-issue-sheet")
	local sheet = assert(element(app, "textbox", "edit-work title 42 changed"))
	assert(sheet.x ~= inline.x or sheet.y ~= inline.y or sheet.w ~= inline.w)
	local second = take_save(app, "Save from sheet")
	assert(first.id ~= second.id)
	assert(first.pin.provider == second.pin.provider and first.pin.name == second.pin.name)
	assert(first.target.id == second.target.id and first.target.revision == second.target.revision)
	assert(first.project == second.project and first.method == second.method)
	assert(first.arguments.title == second.arguments.title and first.arguments.description == second.arguments.description)
	assert(first.submitted.title == second.submitted.title and first.submitted.description == second.submitted.description)
	assert(#app:issue_form("take") == 0)
	assert(app:issue_form("apply", {id = second.id}).status == "applied")
	assert(app:issue_form("reply", {id = second.id}))
	assert(app:issue_form("refresh"))
	local stored = app:issue_form("stored", {project = "edit-work", issue = "42"})
	assert(stored.title == first.arguments.title)
end)

t.screen("client_issue_second_layout keeps native focus and isolates a departed sheet reply", function(app)
	app:resize(390, 844)
	app:issue_form("init")
	app:issue_form("independent", {project = "edit-work", issue = "42"})
	app:issue_form("layout", {name = "sheet"})
	open_editor(app, true)
	assert(element(app, "button", "Independent 31") and element(app, "button", "Independent 32"))
	click(app, "Independent 31")
	local description = app:issue_form("field", {label = "Description"})
	app:click(description)
	for _ = 1, #"Description 31" do app:key("right") end
	app:type(" from sheet")
	app:issue_form("layout", {name = "inline"})
	verify_owner(app, "heiko-default-root")
	app:type(" still focused")
	app:assert_text("Description 31 from sheet still focused")

	app:issue_form("layout", {name = "sheet"})
	click(app, "Open issue sheet")
	local stale = take_save(app, "Save from sheet")
	app:issue_form("layout", {name = "inline"})
	assert(app:issue_form("reject", {id = stale.id}))
	verify_owner(app, "heiko-default-root")
	app:assert_text("Description 31 from sheet still focused")
	assert(not element(app, "button", "Retry save"))
	assert(#app:issue_form("take") == 0)
end)

t.screen("client_issue_second_layout rejects a hardcoded private draft key", function(app)
	app:issue_form("init")
	app:issue_form("layout", {name = "private"})
	app:issue_form("go", {project = "edit-work", issue = "42"})
	app:click("issue-edit")
	assert(app:issue_form("refresh"))
	click(app, "Open issue sheet")
	app:assert_text("The window layout could not be rendered")
	assert(not element(app, "textbox", "edit-work title 42"))
	assert(#app:issue_form("take") == 0)
end)

t.screen("client_issue_second_layout merges drafts created in two isolated native editor windows", function(app)
	app:issue_form("init")
	for _, spec in {
		{window = "first", layout = "inline", title = "Inline draft"},
		{window = "second", layout = "sheet", title = "Sheet draft"},
	} do
		app:issue_form("isolate", {window = spec.window})
		app:issue_form("layout", {name = spec.layout})
		open_editor(app, spec.layout == "sheet")
		local title = app:issue_form("field", {label = "Title"})
		app:click(title)
		for _ = 1, #"edit-work title 42" do app:key("right") end
		for _ = 1, #"edit-work title 42" do app:key("backspace") end
		app:type(spec.title)
		app:assert_text(spec.title)
		assert(#app:issue_form("take") == 0)
	end
	app:issue_form("isolate", {window = "main"})
	app:issue_form("merge")
	open_editor(app, false)
	assert(element(app, "button", "Inline draft") and element(app, "button", "Sheet draft"))
	assert(#app:issue_form("take") == 0)
	click(app, "Sheet draft")
	app:assert_text("Sheet draft")
	local request = take_save(app, "Save")
	assert(request.arguments.title == "Sheet draft")
end)
