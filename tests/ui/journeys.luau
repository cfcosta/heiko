local fixtures = require("fixtures")
-- Multi-screen desktop and phone journeys driven by one scripted host.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

-- Reusable pure-Luau fake host that reacts to WorkspaceEvents from the Rune UI
-- and drives HostUpdates / RunEvents back into HeadlessWorkspace.
local ScriptedHost = {}
ScriptedHost.__index = ScriptedHost

function ScriptedHost.new(app, viewport, spec)
	spec = spec or {}
	local mobile = viewport == "phone"
	return setmetatable({
		app = app,
		models = spec.models or {
			{ id = "gpt-6.2-sol", name = "GPT-6.2 Sol", provider = "ChatGPT", context = 272000 },
			{ id = "gpt-5.4", name = "GPT-5.4", provider = "ChatGPT", context = 256000 },
		},
		default_model = spec.default_model or "gpt-6.2-sol",
		signed_in = spec.signed_in or false,
		pull_requests = spec.pull_requests or false,
		owners = spec.owners or { { id = "personal", name = "Personal" } },
		repos = spec.repos or {},
		available_repos = spec.available_repos or (mobile and {
			{ name = "acme/mobile", description = "Mobile app", branch = "main" },
			{ name = "acme/api", description = "Backend API", branch = "main" },
		} or {
			{ name = "acme/api", description = "Core HTTP API", branch = "main" },
			{ name = "acme/web", description = "Web dashboard", branch = "main" },
			{ name = "acme/docs", description = "Product docs", branch = "main" },
		}),
		id_prefix = mobile and "mrun-" or "scripted-",
		reply_prefix = mobile and "Mobile reply: " or "Working on: ",
		steer_prefix = mobile and "\nMobile steer: " or "\nAcknowledged: ",
		fail_first_clone = spec.fail_first_clone or false,
		next_run = 1,
	}, ScriptedHost)
end

function ScriptedHost:push_catalog()
	self.app:seed_catalog({
		signed_in = self.signed_in,
		chatgpt_connected = self.signed_in,
		pull_requests = self.pull_requests,
		default_model = self.default_model,
		models = self.models,
		owners = fixtures.owners(self.owners),
		repos = if #self.repos > 0 then self.repos else nil,
	})
end

function ScriptedHost:step()
	local events = self.app:take_events()
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.PluginAct ~= nil and ev.PluginAct.plugin == "heiko-chatgpt" then
			self.signed_in = true
			self:push_catalog()
		elseif ev == "RefreshRepos" then
			self.app:host_update({
				Setup = { Repos = self.available_repos },
			})
		elseif type(ev) == "table" and ev.CloneRepo ~= nil then
			local req = ev.CloneRepo
			local failed = self.fail_first_clone
			self.fail_first_clone = false
			if not failed then
				table.insert(self.repos, { name = req.name, branch = "main" })
				self:push_catalog()
			end
			require("checkout").complete(self.app, req.request, if failed then "Failed" else "Added")
		elseif type(ev) == "table" and ev.SetDefaultModel ~= nil then
			self.default_model = ev.SetDefaultModel.choice.model
			self:push_catalog()
		elseif type(ev) == "table" and ev.NewRun ~= nil then
			local req = ev.NewRun
			local id = self.id_prefix .. tostring(self.next_run)
			self.next_run = self.next_run + 1
			self.app:seed_run({
				id = id,
				title = req.prompt,
				owner = "personal",
				checkout = req.checkout,
				model = req.model.model ~= "" and req.model.model or self.default_model,
				prompt = req.prompt,
				-- Echoed so the interface opens the run it asked for.
				request = req.request,
			})
			self.app:run_event({
				TextDelta = {
					run = id,
					parent = json.null,
					delta = self.reply_prefix .. req.prompt,
				},
			})
		elseif type(ev) == "table" and ev.Say ~= nil then
			local req = ev.Say
			self.app:run_event({
				TextDelta = {
					run = req.run,
					parent = json.null,
					delta = self.steer_prefix .. req.text,
				},
			})
		elseif type(ev) == "table" and ev.Cancel ~= nil then
			self.app:run_event({
				RunEnd = {
					run = ev.Cancel.run,
					parent = json.null,
					stop = "Cancelled",
					cost = 0,
				},
			})
		end
	end
	return events
end

t.screen("desktop onboarding recovers from repository and clone failures and opens the workspace", function(app)
	app:fresh()
	app:assert_route("Setup(Welcome)")
	app:assert_visible("Get started")
	app:assert_layout_clean()

	local host = ScriptedHost.new(app, "desktop", {
		signed_in = false,
		pull_requests = true,
		fail_first_clone = true,
	})

	-- Advance from Welcome into ChatGPT model setup, sign in via the scripted host, then request a checkout separately.
	app:click("Get started")
	app:assert_text("ChatGPT")
	app:click("Continue with ChatGPT →")
	host:step()
	app:assert_visible("Continue")
	app:click("Continue")
	app:assert_route("Inbox { done: false, item: None }")
	for _, event in app:take_events() do assert(event ~= "RefreshRepos") end
	app:click("Personal")
	app:click("More")
	app:click("Repositories")
	app:click("Add a repository")
	app:assert_route("Setup(Repos)")
	app:take_events()
	app:assert_layout_clean()

	-- Simulate initial offline repo load failure, then retry via the scripted host.
	app:host_update({ Setup = { Repos = array({}) } })
	app:host_update({ Setup = { ReposFailed = "offline" } })
	app:assert_text("Could not load repositories: offline")

	app:click("Try again")
	host:step()
	app:assert_text("acme/api")
	app:assert_text("acme/web")

	app:click(host.available_repos[1].name)

	-- Clone triggers first-attempt failure on Ready, then Retry clone succeeds.
	app:click("Clone 1 repository")
	host:step()
	app:assert_route("Setup(Cloning)")
	app:assert_visible("Retry clone")

	app:click("Retry clone")
	host:step()
	app:assert_layout_clean()

	app:assert_route("Repositories")
	t.equal(host.repos[1].name, "acme/api")
	app:assert_layout_clean()
end)

t.screen("desktop chat journey creates, switches, steers, and cancels runs", function(app)
	app:fresh()

	local host = ScriptedHost.new(app, "desktop", {
		signed_in = true,
		pull_requests = true,
		owners = {
			{ id = "personal", name = "acme-app" },
			{ id = fixtures.scope("docbert"), name = "docs" },
		},
		repos = { { name = "acme/api", branch = "main" }, { name = "acme/docs", branch = "main" } },
	})
	host:push_catalog()

	-- Exit setup into NewRun.
	app:click("Get started")
	app:click("Continue")
	app:assert_route("Inbox { done: false, item: None }")
	ui.click_button(app, "New run")
	app:assert_route("NewRun")

	-- Pick GPT-5.4 from the inline composer model picker.
	app:click("composer-model-picker")
	app:assert_visible("model-picker-popover")
	app:click("pick-model-gpt-5.4")
	host:step()
	app:assert_text("gpt-5.4")

	-- Start two scripted runs (submitting run 1 auto-navigates to scripted-1).
	app:click("composer-input")
	app:type("Add rate limiting to API")
	app:click("composer-submit")
	host:step()
	app:assert_route('Run(RunId("scripted-1"))')

	ui.click_button(app, "New run")
	app:click("composer-input")
	app:type("Update API changelog")
	app:click("composer-submit")
	host:step()
	app:assert_route('Run(RunId("scripted-2"))')

	-- Both runs appear in the sidebar and clicking switches between them.
	assert(ui.find_button(app, "Add rate limiting to API") ~= nil, "expected scripted-1 in sidebar")
	assert(ui.find_button(app, "Update API changelog") ~= nil, "expected scripted-2 in sidebar")

	ui.click_button(app, "Add rate limiting to API")
	app:assert_route('Run(RunId("scripted-1"))')
	app:assert_text("Working on: Add rate limiting to API")
	app:assert_layout_clean()

	-- Steer run 1 and verify streamed reply appears.
	app:click("composer-input")
	app:type("Include burst limit")
	app:click("composer-submit")
	host:step()
	app:assert_text("Acknowledged: Include burst limit")

	-- Cancel run 1 cleanly.
	ui.click_button(app, "Cancel the run")
	local cancelled = assert(ui.first_event(host:step(), "Cancel"), "missing cancel event")
	t.equal(cancelled.run, "scripted-1")
	app:assert_layout_clean()

	-- Switch to run 2 via sidebar.
	ui.click_button(app, "Update API changelog")
	app:assert_route('Run(RunId("scripted-2"))')
	app:assert_text("Working on: Update API changelog")
	app:assert_layout_clean()
end)

t.screen("phone onboarding clones a selected repository and opens the workspace", function(app)
	app:fresh()
	app:phone()
	app:assert_route("Setup(Welcome)")
	app:assert_visible("Get started")
	app:assert_layout_clean()

	local host = ScriptedHost.new(app, "phone", { signed_in = false, pull_requests = true })

	-- Welcome -> ChatGPT model sign-in -> Continue -> Inbox.
	app:click("Get started")
	app:assert_text("ChatGPT")
	app:assert_layout_clean()
	app:click("Continue with ChatGPT →")
	host:step()
	app:assert_visible("Continue")
	app:assert_layout_clean()
	app:click("Continue")
	app:assert_route("Inbox { done: false, item: None }")
	for _, event in app:take_events() do assert(event ~= "RefreshRepos") end
	app:click("More")
	app:click("Repositories")
	app:click("Add a repository")
	app:assert_route("Setup(Repos)")
	app:take_events()
	app:assert_layout_clean()

	-- Pick one repository and enter the app.
	app:host_update({ Setup = { Repos = host.available_repos } })
	app:assert_text("acme/mobile")
	app:click(host.available_repos[1].name)
	app:assert_layout_clean()

	app:click("Clone 1 repository")
	host:step()
	app:assert_route("Repositories")
	app:assert_layout_clean()
	t.equal(host.repos[1].name, "acme/mobile")
	app:assert_layout_clean()
end)

t.screen("phone chat journey creates, switches, steers, and cancels runs", function(app)
	app:fresh()
	app:phone()

	local host = ScriptedHost.new(app, "phone", {
		signed_in = true,
		pull_requests = true,
		owners = {
			{ id = "personal", name = "mobile-ws" },
		},
		repos = { { name = "acme/mobile", branch = "main" } },
	})
	host:push_catalog()

	-- Exit setup into NewRun.
	app:click("Get started")
	app:click("Continue")
	app:assert_route("Inbox { done: false, item: None }")
	ui.click_button(app, "New run")
	app:assert_route("NewRun")
	app:assert_layout_clean()

	-- Pick model on phone composer.
	app:click("composer-model-picker")
	app:assert_visible("model-picker-popover")
	app:assert_layout_clean()
	app:click("pick-model-gpt-5.4")
	host:step()
	app:assert_text("gpt-5.4")

	-- Start two runs from phone composer (run 1 auto-navigates to mrun-1).
	app:click("composer-input")
	app:type("Fix safe area inset")
	app:click("composer-submit")
	host:step()
	app:assert_route('Run(RunId("mrun-1"))')
	app:assert_layout_clean()

	ui.click_button(app, "New run")
	app:click("composer-input")
	app:type("Polish touch targets")
	app:click("composer-submit")
	host:step()
	app:assert_route('Run(RunId("mrun-2"))')
	app:assert_layout_clean()

	-- Open phone drawer via bottom More tab and select run 1.
	ui.click_button(app, "More")
	assert(ui.find_button(app, "Close menu") ~= nil, "expected phone drawer open")
	assert(ui.find_button(app, "Fix safe area inset") ~= nil, "expected mrun-1 in phone drawer")
	app:assert_layout_clean()

	ui.click_button(app, "Fix safe area inset")
	app:assert_route('Run(RunId("mrun-1"))')
	app:assert_text("Mobile reply: Fix safe area inset")
	app:assert_layout_clean()

	-- Steer run 1 and cancel it on phone.
	app:click("composer-input")
	app:type("Check notch padding")
	app:click("composer-submit")
	host:step()
	app:assert_text("Mobile steer: Check notch padding")
	app:assert_layout_clean()

	ui.click_button(app, "Cancel")
	local cancelled = assert(ui.first_event(host:step(), "Cancel"), "missing cancel event")
	t.equal(cancelled.run, "mrun-1")
	app:assert_layout_clean()

	-- Open phone drawer via bottom More tab to switch to run 2.
	ui.click_button(app, "More")
	assert(ui.find_button(app, "Polish touch targets") ~= nil, "expected mrun-2 in phone drawer")
	ui.click_button(app, "Polish touch targets")
	app:assert_route('Run(RunId("mrun-2"))')
	app:assert_text("Mobile reply: Polish touch targets")
	app:assert_layout_clean()
end)
