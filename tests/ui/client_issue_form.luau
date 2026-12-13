local t = require("heiko").test

local function element(app, kind, label)
	for _, e in app:elements() do
		if e.kind == kind and e.text == label then return e.id end
	end
	return nil
end

local function click(app, label)
	local id = assert(element(app, "button", label), "missing issue editor action " .. label)
	app:assert_hittable(id)
	app:click(id)
end

local function go(app, project, issue)
	app:issue_form("go", { project = project, issue = issue })
	app:assert_route('Issue { issue: "' .. issue .. '" }')
	app:click("issue-edit")
	app:assert_text("Loading the issue")
	assert(app:issue_form("refresh"))
	local root = app:root()
	assert(root.kind == "luau" and root.owner.package == "heiko-default-root" and not root.body_adapter)
end

local function edit(app, label, old, value)
	local id = app:issue_form("field", { label = label })
	app:assert_hittable(id)
	app:click(id)
	for _ = 1, #old do app:key("right") end
	for _ = 1, #old do app:key("backspace") end
	app:type(value)
end

local function only_submission(app)
	local out = app:issue_form("take")
	assert(#out == 1, "wrong issue save request count " .. #out)
	return out[1]
end

local function store(app, project, issue)
	return app:issue_form("stored", {project = project, issue = issue})
end

for _, refresh_first in { false, true } do
	t.screen("client_issue_form saves exact fields and keeps later typing when refresh_first=" .. tostring(refresh_first), function(app)
		if refresh_first then app:resize(390, 844) end
		app:issue_form("init")
		go(app, "edit-work", "42")
		app:take_events()
		for _ = 1, 3 do
			app:elements()
			app:root()
		end
		assert(#app:take_events() == 0)
		edit(app, "Title", "edit-work title 42", "  New title  ")
		edit(app, "Description", "edit-work description 42", "  New body")
		app:key("enter")
		app:type("Second line  ")
		click(app, "Save")
		local sent = only_submission(app)
		assert(sent.method == "edit" and sent.project == "edit-work" and sent.target.id == "42")
		assert(sent.arguments.title == "New title" and sent.arguments.description == "New body\nSecond line")
		assert(sent.submitted.title and sent.submitted.description and sent.submitted.title ~= sent.submitted.description)
		edit(app, "Title", "  New title  ", "Later unsaved title")
		assert(app:issue_form("ack", {id = sent.id}))
		app:assert_text("Saving")
		assert(app:issue_form("apply", {id = sent.id}).status == "applied")
		assert(store(app, "edit-work", "42").title == "New title")
		assert(store(app, "edit-work", "42").description == "New body\nSecond line")
		assert(store(app, "edit-home", "42").title == "edit-home title 42")
		if refresh_first then
			assert(app:issue_form("refresh"))
		else
			assert(app:issue_form("reply", {id = sent.id}))
		end
		app:assert_text("Saving")
		if refresh_first then
			assert(app:issue_form("reply", {id = sent.id}))
		else
			assert(app:issue_form("refresh"))
		end
		app:assert_text("Later unsaved title")
		assert(element(app, "button", "Save"))
		assert(#app:issue_form("take") == 0)
		edit(app, "Title", "Later unsaved title", "  ")
		assert(not element(app, "button", "Save"))
		assert(#app:issue_form("take") == 0)
		click(app, "Cancel")
		app:assert_visible("issue-edit")
		go(app, "edit-work", "42")
		app:assert_text("New title")
		assert(not element(app, "textbox", "Later unsaved title"))
	end)
end

t.screen("client_issue_form isolates departed replies, retries and equal ids in another project", function(app)
	app:issue_form("init")
	go(app, "edit-work", "A")
	edit(app, "Title", "edit-work title A", "Draft for A")
	click(app, "Save")
	local a = only_submission(app)

	app:issue_form("reorder")
	go(app, "edit-work", "B")
	edit(app, "Title", "edit-work title B", "Draft for B")
	assert(app:issue_form("reject", {id = a.id}))
	app:assert_text("Draft for B")
	assert(not element(app, "button", "Retry save"))
	click(app, "Save")
	local b = only_submission(app)
	assert(b.target.id == "B" and b.arguments.title == "Draft for B")
	assert(app:issue_form("reject", {id = b.id}))
	app:assert_text("The draft could not be saved.")
	app:assert_text("Draft for B")
	click(app, "Retry save")
	local retry = only_submission(app)
	assert(retry.id ~= b.id and retry.target.id == "B" and retry.arguments.title == "Draft for B")
	assert(app:issue_form("unknown", {id = retry.id}))
	app:assert_text("Check the status of the save")
	assert(not element(app, "button", "Save"))
	assert(app:issue_form("apply", {id = retry.id}).status == "applied")
	assert(app:issue_form("reply", {id = retry.id}))
	assert(app:issue_form("refresh"))
	app:assert_visible("issue-edit")

	go(app, "edit-home", "A")
	app:assert_text("edit-home title A")
	click(app, "Cancel")
	go(app, "edit-work", "A")
	app:assert_text("Draft for A")
	assert(store(app, "edit-work", "A").title == "edit-work title A")
	assert(store(app, "edit-work", "B").title == "Draft for B")
	assert(not app:issue_form("reject", {id = a.id}))
	assert(#app:issue_form("take") == 0)
end)

t.screen("client_issue_form chooses between drafts and resolves an actual project revision conflict", function(app)
	app:issue_form("init")
	app:issue_form("independent", {project = "edit-work", issue = "42"})
	go(app, "edit-work", "42")
	app:assert_text("Choose the draft")
	assert(element(app, "button", "Independent 31") and element(app, "button", "Independent 32"))
	assert(#app:issue_form("take") == 0)
	click(app, "Independent 32")
	app:assert_text("Description 32")
	app:issue_form("overwrite", {project = "edit-work", issue = "42"})
	click(app, "Save")
	local stale = only_submission(app)
	assert(stale.arguments.title == "Independent 32")
	assert(app:issue_form("apply", {id = stale.id}).status == "conflict")
	assert(app:issue_form("reply", {id = stale.id}))
	app:assert_text("The issue changed")
	app:assert_text("Independent 32")
	assert(not element(app, "button", "Save against current issue"))
	assert(app:issue_form("refresh"))
	app:assert_text("Another editor's title")
	click(app, "Save against current issue")
	local retry = only_submission(app)
	assert(retry.target.revision ~= stale.target.revision)
	assert(retry.arguments.description == "Description 32")
	assert(app:issue_form("apply", {id = retry.id}).status == "applied")
	assert(app:issue_form("reply", {id = retry.id}))
	assert(app:issue_form("refresh"))
	assert(store(app, "edit-work", "42").title == "Independent 32")
	assert(store(app, "edit-home", "42").title == "edit-home title 42")

	go(app, "edit-work", "42")
	app:assert_text("Choose the draft")
	click(app, "Independent 31")
	app:assert_text("Description 31")
	click(app, "Save")
	local denied = only_submission(app)
	app:issue_form("deny")
	assert(app:issue_form("apply", {id = denied.id}).status == "denied")
	assert(app:issue_form("refused", {id = denied.id}))
	app:assert_text("Saving")
	assert(app:issue_form("reply", {id = denied.id}))
	assert(app:issue_form("refresh"))
	app:assert_text("Access to edit this issue was denied.")
	assert(not element(app, "textbox", "Description 31"))
	assert(not element(app, "button", "Save"))
	assert(#app:issue_form("take") == 0)
end)
