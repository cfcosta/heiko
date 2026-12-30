-- One published view drives the sidebar, native editing, and the host request.
local heiko = require("heiko")
local t = heiko.test
local f = require("fixtures")
local ui = require("ui")

local version = "0199b283-f06a-722b-8c75-476700ee0200"
local target = { app = "book", version = version }
local function publish(app, title, installation, chat, body, extra_page, record, others)
	local agent = {
		id = f.actor("beta"),
		name = "Milo",
		chat = chat,
		purpose = "Manage sales",
		status = { state = "waiting" },
		triggers = f.empty,
		used_today = 0,
		grant = { since = 86400, tokens = 0 },
		queued = 0,
		apps = {
			{
				installation = installation or "0199b283-f06a-722b-8c75-476700ee0210",
				target = target,
				can_revert = true,
				view = {
					title = title,
					pages = {
						{ title = "Contacts", body = body or {
							piece = "table",
							head = { "Company", "Contact", "Details" },
							rows = {
								{ {piece="text",text="Orbit"}, {piece="text",text="Ana"}, {piece="button",label="Open Orbit",action="edit",args={id=4}} },
								{ {piece="text",text="Layers"}, {piece="text",text="Leo"}, {piece="button",label="Open Layers",action="edit",args={id=7}} },
							},
						} },
						{ title = "New contact", record = record, body = {
							piece = "card",
							children = {
								{ piece = "input", id = "name", placeholder = "Full name", initial = "Customer" },
								{ piece = "csv", label = "Export CSV", action = "all", args = { private = "server" } },
                                { piece = "row", children = {
                                    { piece = "input", id = "team", placeholder = "Team", keep = true },
									{ piece = "button", label = "Preview", action = "preview" },
									{ piece = "button", label = "Add contact", action = "save", args = { hidden = "local" }, kind = "primary" },
								} },
							},
						} },
					},
				},
			},
		},
	}
	if not title then
		agent.apps = f.empty
	elseif extra_page then
		table.insert(agent.apps[1].view.pages, extra_page)
	end
	for _, other in others or {} do
		table.insert(agent.apps, other)
	end
	local catalog = f.catalog({
		owners = f.owners({
            {id=f.scope("beta"),name=agent.name},
            {id=f.scope("gamma"),name="Atlas"},
        }),
        plugin_data = { ["heiko-agents"] = { agents = { agent, {
            id=f.actor("gamma"), name="Atlas", purpose="Engineering", status={state="waiting"},
            triggers=f.empty, used_today=0, grant={since=86400,tokens=0}, queued=0,
        } } } },
	})
	app:host_update(catalog)
	return catalog
end

local function finish(app, sent, failure)
	app:host_update({ PluginActionFinished = { plugin = "heiko-agents", request = sent.request, error = failure } })
end

local function send(app, button)
	app:click(button)
	local acts = ui.pick(app:take_events(), "PluginAct")
	t.equal(#acts, 1)
	t.equal(acts[1].plugin, "heiko-agents")
	return acts[1]
end

for _, mode in { "desktop", "phone" } do
	t.screen("client_agent_apps " .. mode .. " opens agent settings after the first request", function(app)
		app:desktop()
		app:open("client-inbox")
		publish(app, "Address book", nil, "milo-chat")
		app:click("Milo")
		if mode == "phone" then app:phone() end
		ui.click_button(app, "Inbox")
		app:assert_layout_clean()
		ui.click_button(app, "Agent settings")
		t.equal(app:active_owner(), f.scope("beta"))
		app:assert_text("Daily token limit")
	end)

	t.screen("client_agent_apps " .. mode .. " keeps unsent notes with the right record", function(app)
		local function edit(record)
			publish(app, "Address book", nil, nil, nil, nil, record)
		end
		app:desktop()
		app:open("client-inbox")
		edit("orbit")
		app:click("Milo")
		if mode == "phone" then app:phone() end
		app:click("New contact")
		app:click("app-field-team")
		app:type("Orbit only")
		edit("layers")
		ui.assert_button_absent(app, "Review unsent text")
		app:take_events()
		local unrelated = send(app, "Preview")
		t.equal(unrelated.action.operation.submit_app.fields.team or "", "")
		finish(app, unrelated)
		app:click("app-field-team")
		app:type("Layers only")
		edit("orbit")
		local original = send(app, "Preview")
		t.equal(original.action.operation.submit_app.fields, { team = "Orbit only" })
		finish(app, original)
		edit("layers")
		local next = send(app, "Preview")
		t.equal(next.action.operation.submit_app.fields, { team = "Layers only" })
	end)

	t.screen("client_agent_apps " .. mode .. " keeps edits when another device updates the same record", function(app)
		app:desktop()
		app:open("client-inbox")
		local catalog = publish(app, "Address book", nil, nil, nil, nil, "orbit")
		app:click("Milo")
		app[mode](app)
		app:click("New contact")
		app:click("app-field-team")
		app:type("Sales")
		local book = catalog.Catalog.plugin_data["heiko-agents"].agents[1].apps[1]
		local function update(name, revision)
			app:click("app-field-name")
			app:key("ctrl+a")
			app:type(name)
			book.target = { app = "book", version = "0199b283-f06a-722b-8c75-476700ee02" .. revision }
			book.view.pages[2].body.children[1].initial = "Saved " .. revision
			app:host_update(catalog)
		end

		update("First draft", "41")
		ui.click_button(app, "Review unsent text")
		t.equal(ui.find_by_id(app, "previous-field-1").text, "First draft")
		t.equal(ui.find_by_id(app, "previous-field-2"), nil)
		ui.click_button(app, "Close")
		update("Second draft", "42")
		ui.click_button(app, "Review unsent text")
		ui.click_button(app, "Next draft")
		t.equal(ui.find_by_id(app, "previous-field-1").text, "Second draft")
		ui.click_button(app, "Discard old draft")
		ui.click_button(app, "Review unsent text")
		t.equal(ui.find_by_id(app, "previous-field-1").text, "First draft")
		ui.click_button(app, "Close")
		t.equal(ui.pick(app:take_events(), "PluginAct"), {})
		local sent = send(app, "Preview")
		t.equal(sent.action.operation.submit_app.fields, { name = "Saved 42", team = "Sales" })
	end)

	t.screen("client_agent_apps " .. mode .. " recovers unsent forms across tabs and records", function(app)
		local function edit(record, installation)
			publish(app, "Address book", installation, nil, nil, {
				title = "Calls", body = { piece = "input", id = "team", placeholder = "Caller" },
			}, record)
		end
		app:desktop()
		app:open("client-inbox")
		edit("orbit")
		app:click("Milo")
		app[mode](app)
		app:click("New contact")
		app:click("app-field-team")
		app:type("Orbit only")
		edit("layers")
		app:click("app-field-team")
		app:type("Layers only")
		app:click("Calls")
		app:click("app-field-team")
		app:type("Call back")
		app:click("New contact")
		edit("saved")
		app:click("app-field-team")
		app:type("Already sent")
		app:take_events()
		local sent = send(app, "Preview")
		edit("orbit", "0199b283-f06a-722b-8c75-476700ee0220")
		finish(app, sent)

		ui.click_button(app, "Review unsent text")
		app:assert_text("Draft 1 of 3")
		t.equal(ui.find_by_id(app, "previous-field-1").text, "Orbit only")
		ui.click_button(app, "Next draft")
		t.equal(ui.find_by_id(app, "previous-field-1").text, "Layers only")
		ui.click_button(app, "Discard old draft")
		ui.click_button(app, "Review unsent text")
		app:assert_text("Draft 1 of 2")
		t.equal(ui.find_by_id(app, "previous-field-1").text, "Orbit only")
		ui.click_button(app, "Next draft")
		app:assert_text("Unsent text · Calls")
		t.equal(ui.find_by_id(app, "previous-field-1").text, "Call back")
		app:assert_layout_clean()
		ui.click_button(app, "Discard old draft")
		ui.click_button(app, "Review unsent text")
		ui.assert_button_absent(app, "Next draft")
		ui.click_button(app, "Discard old draft")
		ui.assert_button_absent(app, "Review unsent text")
	end)

	t.screen("client_agent_apps " .. mode .. " keeps the tab but separates a previous form", function(app)
		app:desktop()
		app:open("client-inbox")
		local catalog = publish(app, "Address book")
		app:click("Milo")
		app[mode](app)
		app:click("New contact")
		ui.assert_button_absent(app, "Review unsent text")
		app:click("app-field-name")
		app:key("ctrl+a")
		app:type("Sent name")
		app:take_events()
		local sent = send(app, "Preview")
		app:click("app-field-team")
		app:type("Private notes")

		local agents = catalog.Catalog.plugin_data["heiko-agents"].agents
		local book = agents[1].apps[1]
		book.installation = "0199b283-f06a-722b-8c75-476700ee0220"
		book.target = { app = "book", version = "0199b283-f06a-722b-8c75-476700ee0221" }
		local pages = book.view.pages
		table.insert(pages, 2, { title = "Pipeline", body = { piece = "heading", text = "Active deals" } })
		pages[3].body.children[3].children[1].id = "group"
		agents[2].apps = { book }
		app:host_update(catalog)
		finish(app, sent)
		app:assert_hittable("app-field-group")
		app:click("app-field-group")
		app:type("New group")
		ui.click_button(app, "Review unsent text")
		ui.assert_button_absent(app, "Add contact")
		t.equal(ui.find_by_id(app, "previous-field-1").text, "Private notes")
		t.equal(ui.find_by_id(app, "previous-field-2"), nil)
		app:assert_layout_clean()
		ui.click_button(app, "Close")
		t.equal(ui.pick(app:take_events(), "PluginAct"), {})
		local current = send(app, "Preview")
		t.equal(current.action.operation.submit_app.fields, { group = "New group" })
		t.equal(current.action.operation.submit_app.page, 3)
		finish(app, current)

		if mode == "phone" then app:click("More") end
		app:click("Atlas")
		app:assert_text("Orbit")
		ui.assert_button_absent(app, "Review unsent text")
		if mode == "phone" then app:click("More") end
		app:click("Milo")
		ui.click_button(app, "Review unsent text")
		ui.click_button(app, "Discard old draft")
		ui.assert_button_absent(app, "Review unsent text")
		app:assert_hittable("app-field-group")

		table.remove(pages, 3)
		book.installation = "0199b283-f06a-722b-8c75-476700ee0230"
		app:host_update(catalog)
		app:assert_text("Orbit")
		ui.assert_button_absent(app, "Review unsent text")
	end)

	t.screen("client_agent_apps " .. mode .. " Inbox opens a published app and its added tab", function(app)
		app:desktop()
		app:open("client-inbox")
		publish(app, nil)
		app:click("Milo")
		app[mode](app)
		app:take_events()
		app:click("team-message")
		app:type("Build an address book")
		local sent = send(app, "Send")
		t.equal(sent.action, { act = "for", agent = f.actor("beta"), operation = { say = "Build an address book" } })
		finish(app, sent)
		ui.assert_button_absent(app, "Open Address book · Contacts")
		publish(app, "Address book", nil, "milo-chat")
		ui.assert_default_root(app)
		app:assert_layout_clean()
		ui.click_button(app, "Open Address book · Contacts")
		app:assert_text("Orbit")
		ui.click_button(app, "Inbox")
		ui.click_button(app, "Done")
		ui.assert_button_absent(app, "Open Address book · Contacts")
		ui.click_button(app, "Waiting")
		local previous = assert(ui.button_id(app, "Open Address book · New contact"))
		publish(app, "Address book", "0199b283-f06a-722b-8c75-476700ee0220", "milo-chat", nil, {
			title = "Pipeline", body = { piece = "heading", text = "Active deals" },
		})
		ui.assert_not_hittable(app, previous, "previous installation shortcut was retired")
		ui.click_button(app, "Open Address book · Pipeline")
		app:assert_text("Active deals")
		t.equal(app:active_owner(), f.scope("beta"))
		ui.click_button(app, "Contacts")
		app:assert_text("Orbit")
		t.equal(ui.pick(app:take_events(), "PluginAct"), {})
	end)

	t.screen("client_agent_apps " .. mode .. " opens a new page alongside the unread reply", function(app)
		app:desktop()
		app:open("client-inbox")
		publish(app, nil)
		app:click("Milo")
		app[mode](app)
		publish(app, "Address book", nil, "milo-chat")
		local chat = f.live_run("milo-routine", f.scope("beta"))
		chat.title = "Add a pipeline"
		chat.items = { { User = "Add a pipeline" }, { Text = "The Pipeline page is ready." } }
		chat.status = { Finished = "Stop" }
		local others = {}
		for index, name in { "Inventory", "Notes" } do
			table.insert(others, {
				installation = "0199b283-f06a-722b-8c75-476700ee023" .. index,
				target = { app = string.lower(name), version = version },
				can_revert = false,
				view = { title = name, pages = { { title = "All", body = { piece = "text", text = name } } } },
			})
		end
		publish(app, "Address book", "0199b283-f06a-722b-8c75-476700ee0220", "milo-chat", nil, {
			title = "Pipeline", body = { piece = "heading", text = "Active deals" },
		}, nil, others)
		app:host_update({ Run = chat })
		app:assert_text("Add a pipeline")
		ui.click_button(app, "Apps")
		ui.assert_default_root(app)
		app:assert_layout_clean()
		app:assert_text("Open Notes")
		ui.click_button(app, "Close")
		app:assert_text("Add a pipeline")
		ui.click_button(app, "Apps")
		ui.click_button(app, "Open Address book · Pipeline")
		app:assert_text("Active deals")
		ui.click_button(app, "Inbox")
		app:assert_text("Add a pipeline")
	end)

	t.screen("client_agent_apps " .. mode .. " keeps record details together and dispatches in view order", function(app)
		app:desktop()
		app:open("client-inbox")
		publish(app, "Inventory", nil, nil, { piece = "stack", children = {
			{ piece = "row", children = {
				{ piece = "heading", text = "Supplies" },
				{ piece = "badge", text = "1 item" },
				{ piece = "row", children = {
					{ piece = "csv", label = "Download", action = "all" },
					{ piece = "button", label = "New item", action = "new", kind = "primary" },
				} },
			} },
			{ piece = "row", children = {
				{ piece = "input", id = "query", placeholder = "Search supplies" },
				{ piece = "button", label = "Find", action = "find" },
			} },
			{ piece = "row", children = {
				{ piece = "button", label = "All", action = "all" },
				{ piece = "button", label = "New", action = "newStock", kind = "ghost" },
				{ piece = "button", label = "On shelf", action = "shelf", kind = "ghost" },
				{ piece = "button", label = "Reserved", action = "reserved", kind = "ghost" },
				{ piece = "button", label = "Out", action = "out", kind = "ghost" },
			} },
			{ piece = "table", head = { "Name", "Unit", "Cost", "Stock" }, rows = { {
				{ piece = "stack", children = {
					{ piece = "button", label = "Pencil", action = "edit", kind = "ghost" },
					{ piece = "text", text = "Graphite" },
				} },
				{ piece = "badge", text = "Box" },
				{ piece = "text", text = "$12" },
				{ piece = "badge", text = "Low", hot = true },
			} } },
		} })
		app:click("Milo")
		if mode == "phone" then
			app:phone()
			app:click("More")
			app:click("Inventory")
		end
		ui.assert_default_root(app)
		app:assert_layout_clean()
		local function label(text)
			return assert(ui.find_element(app, function(el) return el.text == text end), text)
		end
		local query = assert(ui.find_by_id(app, "app-field-query"))
		t.equal(math.abs(label("Find").y - query.y) < 15, true)
		t.equal(label("New item").x > label("Download").x, true)
		t.equal(label("Reserved").x < label("Out").x, true)
		t.equal(label("Pencil").y < label("Graphite").y, true)
		t.equal(label("Unit").x < label("Cost").x, true)
		if mode == "phone" then
			t.equal(label("Graphite").y < label("Unit").y, true)
			app:resize(320, 844)
			app:assert_layout_clean()
			app:phone()
		else
			t.equal(label("Download").x > label("Stock").x, true)
		end
		app:take_events()
		local row = send(app, "Pencil")
		t.equal(row.action.operation.submit_app.button, 8)
		t.equal(row.action.operation.submit_app.page, 1)
	end)

	t.screen("client_agent_apps " .. mode .. " navigates and submits the visible form", function(app)
		app:desktop()
		app:open("client-inbox")
		publish(app, "Address book")
		t.equal(ui.has_text(app, "Address book"), false)
		app:click("Milo")
        -- An agent with a published app opens right into the work.
        t.equal(app:active_owner(), f.scope("beta"))
        t.equal(ui.has_text(app,"Orbit"),true)
		if mode == "phone" then
			app:phone()
            app:click("More")
            app:click("Address book")
        end
		ui.assert_default_root(app)
		t.equal(ui.has_text(app, "Orbit"), true)
		app:assert_layout_clean()
		app:take_events()
		local row = send(app, "Open Layers")
		t.equal(row.action.operation.submit_app.button, 2)
		t.equal(row.action.operation.submit_app.page, 1)
		finish(app, row)
		app:click("New contact")
		app:click("app-field-name")
		app:key("ctrl+a")
		app:type("Érica")
		app:click("app-field-team")
		app:type("Sales")
		app:assert_layout_clean()
		app:take_events()
		local sent = send(app, "Add contact")
		t.equal(sent.action, { act = "for", agent = f.actor("beta"), operation = { submit_app = { target = target, page = 2, button = 2, fields = { name = "Érica", team = "Sales" } } } })
		finish(app, sent, "Pick a different name")
		t.equal(ui.has_text(app, "Pick a different name"), true)
		local retry = send(app, "Add contact")
		t.equal(retry.action, sent.action)
		finish(app, sent, "Late duplicate")
		t.equal(ui.has_text(app, "Late duplicate"), false)
		finish(app, retry)
		local next = send(app, "Preview")
		t.equal(next.action.operation.submit_app.fields, { team = "Sales" })
		finish(app, next)
		app:click("Restore previous version")
		app:click("Cancel")
		ui.quiet(app)
		app:click("Restore previous version")
		local restore = send(app, "Restore")
		t.equal(restore.action, { act = "for", agent = f.actor("beta"), operation = { revert_app = target } })
		finish(app, restore)
		publish(app, "People", "0199b283-f06a-722b-8c75-476700ee0220")
		ui.assert_button_absent(app, "Review unsent text")
		app:click("app-field-name")
		app:key("ctrl+a")
		app:key("backspace")
		local fresh = send(app, "Add contact")
		t.equal(fresh.action.operation.submit_app.fields, { name = "" })
	end)
end

t.screen("client_agent_apps a reminder and app links share the Inbox across a resize", function(app)
	app:desktop()
	app:open("client-inbox")
	publish(app, nil)
	app:click("Milo")
	local catalog = publish(app, "Address book", nil, "milo-chat")
	local milo = catalog.Catalog.plugin_data["heiko-agents"].agents[1]
	milo.notices = { {
		id = "0199b283-f06a-722b-8c75-476700ee0012", at = 1700000003, kind = "note",
		text = "Follow up with Orbit",
	} }
	app:host_update(catalog)
	app:phone()
	local open = "Open Address book · Contacts"
	app:assert_text("Follow up with Orbit")
	ui.assert_button_absent(app, open)
	-- With only one app, Apps skips the listing sheet and opens the app directly.
	ui.click_button(app, "Apps")
	app:assert_text("Orbit")
	app:desktop()
	ui.click_button(app, "Inbox")
	app:assert_layout_clean()
	app:assert_text("Follow up with Orbit")
	ui.assert_button_absent(app, "Apps")
	app:click(ui.only_hittable_button(app, open))
	app:assert_text("Orbit")
end)

t.screen("client_agent_apps talk to the owner without leaving the page",function(app)
    app:desktop()
    app:open("client-inbox")
    publish(app,"Address book",nil,"milo-chat")
    local chat = f.live_run("milo-chat",f.scope("beta"))
    chat.items = {{User="Build a customer tracker"},{Heiko="Private event"},{Text="The address book is ready."}}
    app:host_update({Run=chat})
    app:click("Milo")
    ui.assert_default_root(app)
    ui.assert_button_absent(app, "Full chat")
    t.equal(ui.has_text(app,"Build a customer tracker"),true)
    t.equal(ui.has_text(app,"The address book is ready."),true)
    t.equal(ui.has_text(app,"Private event"),false)
    app:take_events()
    app:click("Send")
    t.equal(ui.has_text(app,"Write a message first"),true)
    ui.quiet(app)
    app:click("team-message")
    app:type("Export contacts")
    local sent=send(app,"Send")
    t.equal(sent.action,{ act = "for", agent = f.actor("beta"), operation = { say = "Export contacts" } })
    app:click("team-message")
    app:key("ctrl+a")
    app:type("Include a header")
    finish(app,sent)
    local second=send(app,"Send")
    t.equal(second.action.operation.say,"Include a header")
    finish(app,second,"Chat is unavailable")
    t.equal(ui.has_text(app,"Chat is unavailable"),true)
    local retry=send(app,"Send")
    t.equal(second.action,retry.action)
    finish(app,retry)
    app:assert_layout_clean()
    app:phone()
    app:take_events()
    local full=send(app,"Chat with Milo")
    t.equal(full.action,{ act = "for", agent = f.actor("beta"), operation = "chat" })
end)

t.screen("client_agent_apps owner changes separate messages and expose the right tools",function(app)
    app:desktop()
    app:open("client-inbox")
    publish(app,"Issues")
    app:click("Milo")
    t.equal(ui.has_text(app,"Orbit"),true)
    app:click("team-message")
    app:type("Follow up with Orbit")
    app:click("Atlas")
    ui.assert_default_root(app)
    t.equal(app:active_owner(),f.scope("gamma"))
    t.equal(ui.has_text(app,"Engineering"),true)
    t.equal(ui.has_text(app,"Orbit"),false)
    app:click("team-message")
    app:type("Check the build")
    app:take_events()
    local m=send(app,"Send")
    t.equal(m.action,{ act = "for", agent = f.actor("gamma"), operation = { say = "Check the build" } })
    app:click("Milo")
    finish(app,m)
    app:take_events()
    local other=send(app,"Send")
    t.equal(other.action,{ act = "for", agent = f.actor("beta"), operation = { say = "Follow up with Orbit" } })
    finish(app,other)
    t.equal(ui.has_text(app,"Triggers and timers"),false)
    app:click("More")
    ui.assert_default_root(app)
    t.equal(ui.has_text(app,"Triggers and timers"),true)
    app:click("Manage team")
    ui.assert_default_root(app)
    app:click("Add agent")
    ui.assert_default_root(app)
    app:assert_layout_clean()
end)

for _, mode in { "desktop", "phone" } do
	t.screen("client_agent_apps " .. mode .. " saves only a matching export and can cancel", function(app)
		app:desktop()
		app:open("client-inbox")
		publish(app, "Address book")
		app:click("Milo")
		if mode == "phone" then app:phone() end
		app:click("New contact")
		app:take_events()
		local function reply(id, table)
			app:host_update({ PluginReply = { plugin = "heiko-agents", request = id, reply = table } })
		end
		local sent = send(app, "Export CSV")
		t.equal(sent.action, { act = "for", agent = f.actor("beta"), operation = { export_app = {
			target = target, page = 2, download = 1,
		} } })
		local sheet = { columns = {"Company"}, rows = { {"Orbit"} } }
		reply(version, sheet)
		reply(sent.request, sheet)
		finish(app, sent)
		reply(sent.request, sheet)
		app:resolve_file_dialog(nil)
		t.equal(#app:take_documents(), 0)
		local chosen = send(app, "Export CSV")
		reply(chosen.request, sheet)
		finish(app, chosen)
		app:resolve_file_dialog("chosen.csv")
		t.equal(app:take_documents(), { '"Company"\r\n"Orbit"\r\n' })
		local retried = send(app, "Export CSV")
		reply(retried.request, {columns = {"Company"}, rows = { {"too", "many"} }})
		finish(app, retried)
		app:assert_text("The export is not a valid table.")
		local final = send(app, "Export CSV")
		finish(app, final, "App changed.")
		app:assert_text("App changed.")
		app:assert_layout_clean()
	end)
end

t.screen("client_agent_apps renders markdown in agent chat and hides it from desktop Inbox", function(app)
	app:desktop()
	app:open("client-inbox")
	publish(app, "Address book", nil, "milo-chat")
	local chat = f.live_run("milo-chat", f.scope("beta"))
	chat.title = "Untitled"
	chat.status = { Finished = "Stop" }
	chat.items = {
		{ User = "help me plan a trip to greece from GRU in march" },
		{ Heiko = "Private event" },
		{ Tool = {
			call_id = "call-1",
			tool = "codemode",
			summary = "99 lines",
			state = { Done = { summary = "ok" } },
			data = { args = {}, updates = { "ran" } },
			size = 0,
		} },
		{ Text = "Built and published **Greece from GRU · March** in your workspace." },
		{ TurnEnd = { turn = 1 } },
	}
	app:host_update({ Run = chat })
	app:click("Milo")
	ui.assert_default_root(app)
	-- Right-hand Chat with Milo renders the real native transcript: formatted Markdown,
	-- Spine tool cards, and no leaked private Heiko events.
	t.equal(ui.has_text(app, "codemode"), true)
	t.equal(ui.has_text(app, "99 lines"), true)
	t.equal(ui.has_text(app, "Private event"), false)
	t.equal(ui.has_text(app, "Built and published Greece from GRU · March in your workspace."), true)
	t.equal(ui.has_text(app, "**Greece from GRU · March**"), false)
	-- Because Chat with Milo is visible on desktop, the same chat is not duplicated in Inbox.
	app:click("Inbox")
	ui.assert_button_absent(app, "Open the run")
	t.equal(ui.has_text(app, "1 reply unread."), false)
	app:assert_layout_clean()

	-- When a new reply arrives on phone (where the right chat rail is absent), Inbox shows it.
	app:phone()
	chat.items = {
		{ User = "help me plan a trip to greece from GRU in march" },
		{ Text = "Built and published **Greece from GRU · March** in your workspace." },
		{ TurnEnd = { turn = 1 } },
		{ Text = "Added ferry notes." },
		{ TurnEnd = { turn = 2 } },
	}
	app:host_update({ Run = chat })
	t.equal(ui.has_text(app, "1 reply unread."), true)
end)

for _, mode in { "desktop", "phone" } do
	t.screen("client_agent_apps " .. mode .. " renders and interacts with Tier 1-3 CRM components", function(app)
		local overview_body = {
			piece = "stack",
			children = {
				{ piece = "prose", markdown = "**Q4** pipeline summary" },
				{ piece = "rule" },
				{ piece = "alert", tone = "warn", title = "Overdue deals", text = "2 follow-ups past due" },
				{ piece = "row", children = {
					{ piece = "metric", label = "Open pipeline", value = "$142k", delta = "+12%", tone = "good" },
					{ piece = "metric", label = "Win rate", value = "42%", tone = "info" },
				} },
				{ piece = "progress", value = 75, label = "Quarter goal", tone = "info" },
				{ piece = "disclosure", title = "Deal notes", open = false, children = {
					{ piece = "text", text = "Decision expected Friday" },
				} },
				{ piece = "details", rows = {
					{ label = "Owner", value = { piece = "text", text = "Milo" } },
					{ label = "Region", value = { piece = "badge", text = "Americas", hot = false } },
				} },
				{ piece = "switch", label = "Auto-remind", detail = "Daily at 9am", on = true, action = "toggle_remind", args = { id = 1 } },
				{ piece = "choice", id = "priority", label = "Priority", options = { "Low", "Medium", "High" }, initial = "Low", style = "pills" },
				{ piece = "choice", id = "stage", label = "Stage", options = { "Lead", "Proposal", "Won" }, initial = "Lead", style = "dropdown" },
				{ piece = "row", children = {
					{ piece = "input", id = "amount", kind = "number", prefix = "$", suffix = "USD", placeholder = "10000", initial = "40000" },
					{ piece = "input", id = "due", kind = "date", placeholder = "2026-12-31", initial = "2026-12-31" },
				} },
				{ piece = "row", children = {
					{ piece = "drawer", trigger = "Inspect deal", title = "Deal details", kind = "plain", children = {
						{ piece = "text", text = "Signed NDA on file" },
						{ piece = "button", label = "Close won", action = "win", args = { id = 1 }, kind = "primary" },
					} },
					{ piece = "button", label = "Delete deal", action = "delete", args = { id = 1 }, kind = "ghost", confirm = "Delete this deal permanently?" },
				} },
				{
					piece = "table",
					head = { "Deal", "Value" },
					sortable = true,
					searchable = true,
					rows = {
						{ { piece = "text", text = "Zephyr" }, { piece = "mono", text = "$10k" } },
						{ { piece = "text", text = "Alpha" }, { piece = "mono", text = "$50k" } },
					},
				},
			},
		}
		local pipeline_page = {
			title = "Pipeline",
			body = {
				piece = "stack",
				children = {
					{ piece = "board", columns = {
						{ title = "Lead", badge = "1", items = {
							{ piece = "card", children = {
								{ piece = "text", text = "Orbit" },
								{ piece = "button", label = "Advance Orbit", action = "advance", args = { id = 1 }, kind = "primary" },
							} },
						} },
						{ title = "Won", badge = "1", items = {
							{ piece = "card", children = {
								{ piece = "text", text = "Layers" },
							} },
						} },
					} },
					{ piece = "chart", kind = "horizontal_bar", title = "Pipeline by stage", unit = "k", series = {
						{ label = "Lead", value = 40, tone = "info" },
						{ label = "Won", value = 102, tone = "good" },
					} },
					{ piece = "timeline", items = {
						{ date = "2026-12-20", title = "Discovery call", detail = "Budget confirmed", badge = "Done", tone = "good", children = f.empty },
					} },
					{ piece = "code", lang = "sql", text = "SELECT count(*) FROM deals" },
					{ piece = "empty", text = "No archived deals" },
				},
			},
		}

		app:desktop()
		app:open("client-inbox")
		publish(app, "CRM", nil, nil, overview_body, pipeline_page)
		app:click("Milo")
		if mode == "phone" then
			app:phone()
			app:click("More")
			app:click("CRM")
		end
		ui.assert_default_root(app)
		app:assert_layout_clean()

		-- Tier 1 & 2 rendering on Overview page.
		app:assert_text("Overdue deals")
		app:assert_text("Open pipeline")
		app:assert_text("$142k")
		app:assert_text("Quarter goal")
		app:assert_text("Milo")
		app:assert_text("Americas")
		app:assert_text("Auto-remind")
		app:assert_text("Zephyr")
		app:assert_text("Alpha")

		local function scroll_and_click(label)
			local id = ui.button_id(app, label)
			if id then
				app:scroll_into_view(id)
				app:click(id)
			else
				app:scroll_into_view(label)
				app:click(label)
			end
		end

		-- Disclosure toggles open.
		t.equal(ui.has_text(app, "Decision expected Friday"), false)
		scroll_and_click("▸ Deal notes")
		app:assert_text("Decision expected Friday")
		app:assert_layout_clean()

		-- Choice pill selection and number input update submitted fields.
		scroll_and_click("High")
		app:scroll_into_view("app-field-amount")
		app:click("app-field-amount")
		app:key("ctrl+a")
		app:type("55000")
		app:take_events()

		-- Table sorting flips Zephyr / Alpha order.
		local function y_of(text)
			return assert(ui.find_element(app, function(el) return el.text == text end), text).y
		end
		t.equal(y_of("Zephyr") < y_of("Alpha"), true)
		scroll_and_click("Deal")
		t.equal(y_of("Alpha") < y_of("Zephyr"), true)
		app:assert_layout_clean()

		-- Drawer opens, displays content, and submits its button with picked choice and typed input.
		scroll_and_click("Inspect deal")
		app:assert_text("Signed NDA on file")
		app:assert_layout_clean()
		local won = send(app, "Close won")
		t.equal(won.action.operation.submit_app.page, 1)
		t.equal(won.action.operation.submit_app.button, 2)
		t.equal(won.action.operation.submit_app.fields.priority, "High")
		t.equal(won.action.operation.submit_app.fields.amount, "55000")
		finish(app, won)
		if ui.button_id(app, "Close") then
			ui.click_button(app, "Close")
		end

		-- Destructive button with confirm waits for explicit confirmation.
		app:take_events()
		scroll_and_click("Delete deal")
		t.equal(ui.pick(app:take_events(), "PluginAct"), {})
		app:assert_text("Delete this deal permanently?")
		app:assert_layout_clean()
		local deleted = send(app, "Confirm")
		t.equal(deleted.action.operation.submit_app.page, 1)
		t.equal(deleted.action.operation.submit_app.button, 3)
		finish(app, deleted)
		if ui.button_id(app, "Cancel") then
			ui.click_button(app, "Cancel")
		end

		-- Tier 2 & 3 rendering on Pipeline page (board, chart, timeline, code, empty).
		scroll_and_click("Pipeline")
		app:assert_text("Orbit")
		app:assert_text("Layers")
		app:assert_text("Pipeline by stage")
		app:assert_text("Discovery call")
		app:assert_text("Budget confirmed")
		app:assert_text("SELECT count(*) FROM deals")
		app:assert_text("No archived deals")
		app:assert_layout_clean()
	end)
end

for _, mode in { "desktop", "phone" } do
	t.screen("client_agent_apps " .. mode .. " shows agent home instead of empty Personal Inbox", function(app)
		app:desktop()
		app:open("client-inbox")
		publish(app, nil, nil, "milo-chat")
		local chat = f.live_run("milo-chat", f.scope("beta"))
		chat.status = { Finished = "Stop" }
		chat.items = { { User = "Hello" }, { Text = "Ready to help." }, { TurnEnd = { turn = 1 } } }
		app:host_update({ Run = chat })
		app:click("Milo")
		if mode == "phone" then app:phone() end
		ui.assert_default_root(app)
		app:assert_layout_clean()

		-- Agent home replaces "All caught up" and "+ New run" with agent identity, empty apps card, and actions.
		app:assert_text("Milo")
		app:assert_text("Manage sales")
		app:assert_text("No apps yet")
		ui.assert_not_text(app, "All caught up")
		ui.assert_not_text(app, "Runs waiting for your input and completed updates appear here.")
		if mode == "desktop" then
			ui.assert_button_absent(app, "New run")
		end

		if mode == "desktop" then
			-- Desktop chat rail is open, so quick suggestions prefill the chat composer.
			ui.click_button(app, "Build an app")
			app:take_events()
			local sent = send(app, "Send")
			t.equal(sent.action.operation.say, "Build me an app for tracking projects, deadlines and next steps.")
			finish(app, sent)
		else
			-- Phone has no inline chat composer, so composer-prefill suggestions stay hidden.
			ui.assert_button_absent(app, "Build an app")
			ui.assert_button_absent(app, "Set a routine")
		end

		ui.click_button(app, "View issues")
		app:assert_route("Issues { view: Board, column: None, filters: {} }")
	end)
end

t.screen("client_agent_apps agent home lists routines, status, and opens triggers page", function(app)
	app:desktop()
	app:open("client-inbox")
	local catalog = publish(app, nil, nil, "milo-chat")
	local milo = catalog.Catalog.plugin_data["heiko-agents"].agents[1]
	milo.status = { state = "working" }
	milo.scheduled = {
		{
			name = "weekly-review",
			id = "0199b283-f06a-722b-8c75-476700ee0810",
			note = "Review pipeline",
			when = { kind = "repeat", cadence = "daily_at", at = "09:00", days = { "Mon" } },
			action = "wake",
			next = 1700000300,
		},
	}
	app:host_update(catalog)
	app:click("Milo")
	ui.assert_default_root(app)
	app:assert_layout_clean()

	app:assert_text("Milo")
	app:assert_text("Working")
	app:assert_text("Routines")
	app:assert_text("weekly-review")
	ui.assert_not_text(app, "All caught up")
	ui.assert_button_absent(app, "Set a routine")

	ui.click_button(app, "See all")
	app:assert_text("Milo / Triggers and timers")
	app:assert_layout_clean()

	-- Brand-new agent (Atlas) still lands on first_request smoothly.
	app:click("Atlas")
	app:assert_text("What should Atlas do first?")
	app:assert_layout_clean()
end)

t.screen("client_agent_apps renders many drawers with confirm buttons without exceeding overlay limit", function(app)
	local cards = {}
	for i = 1, 5 do
		local name = "agent-" .. i
		table.insert(cards, {
			piece = "card",
			children = {
				{ piece = "heading", text = name },
				{
					piece = "drawer",
					trigger = "Controls " .. i,
					title = name,
					kind = "ghost",
					children = {
						{ piece = "button", label = "Check in " .. i, action = "checkin", args = { agent = name }, kind = "primary", confirm = "Ask " .. name .. " for an update?" },
						{ piece = "button", label = "Pause " .. i, action = "pause", args = { agent = name }, kind = "plain", confirm = "Pause " .. name .. "?" },
					},
				},
			},
		})
	end
	app:desktop()
	app:open("client-inbox")
	publish(app, "Mission Control", nil, "milo-chat", { piece = "stack", children = cards })
	app:click("Milo")
	ui.assert_default_root(app)
	app:assert_layout_clean()
	app:assert_text("agent-5")
	ui.click_button(app, "Controls 5")
	app:assert_text("Check in 5")
	ui.click_button(app, "Check in 5")
	app:assert_text("Ask agent-5 for an update?")
	app:take_events()
	local sent = send(app, "Confirm")
	t.equal(sent.action.operation.submit_app.page, 1)
	t.equal(sent.action.operation.submit_app.button, 9)
	finish(app, sent)
end)
