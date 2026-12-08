-- End-to-end mobile (phone width 390x844) interactive workflow tests:
-- scripted onboarding, scripted run lifecycle + drawer switching,
-- bottom tabs + More menu + back button, and mobile screen sweeps.
local heiko = require("heiko")
local t = heiko.test

-- Compact pure-Luau fake host for mobile scripted journeys.
local function make_host(app, spec)
	spec = spec or {}
	local host = {
		app = app,
		models = spec.models or {
			{ id = "gpt-6.2-sol", name = "GPT-6.2 Sol", provider = "ChatGPT", context = 272000 },
			{ id = "gpt-5.4", name = "GPT-5.4", provider = "ChatGPT", context = 256000 },
		},
		default_model = spec.default_model or "gpt-6.2-sol",
		signed_in = spec.signed_in or false,
		pull_requests = spec.pull_requests or false,
		projects = spec.projects or {},
		available_repos = spec.available_repos or {
			{ name = "acme/mobile", description = "Mobile app", branch = "main", selected = false },
			{ name = "acme/api", description = "Backend API", branch = "main", selected = false },
		},
		next_run = 1,
	}

	function host:push_catalog()
		self.app:seed_catalog({
			signed_in = self.signed_in,
			chatgpt_connected = self.signed_in,
			pull_requests = self.pull_requests,
			default_model = self.default_model,
			models = self.models,
			projects = self.projects,
		})
	end

	function host:step()
		local events = self.app:take_events()
		for _, ev in ipairs(events) do
			if type(ev) == "table" and ev.PluginAct ~= nil and ev.PluginAct.plugin == "heiko-chatgpt" then
				self.signed_in = true
				self:push_catalog()
			elseif ev == "RefreshRepos" then
				self.app:host_update({ Setup = { Repos = self.available_repos } })
			elseif type(ev) == "table" and ev.CloneRepos ~= nil then
				local req = ev.CloneRepos
				local project_name = (type(req.into) == "table" and req.into.New) or "acme"
				local cloned = {}
				for _, repo_name in ipairs(req.repos) do
					self.app:host_update({
						Setup = {
							Clone = {
								name = repo_name,
								state = "Ready",
								id = repo_name,
							},
						},
					})
					table.insert(cloned, { name = repo_name, branch = "main" })
				end
				if #cloned > 0 then
					table.insert(self.projects, {
						id = project_name,
						name = project_name,
						repos = cloned,
					})
					self:push_catalog()
				end
			elseif type(ev) == "table" and ev.SetDefaultModel ~= nil then
				self.default_model = ev.SetDefaultModel.choice.model
				self:push_catalog()
			elseif type(ev) == "table" and ev.NewRun ~= nil then
				local req = ev.NewRun
				local id = "mrun-" .. tostring(self.next_run)
				self.next_run = self.next_run + 1
				self.app:seed_run({
					id = id,
					title = req.prompt,
					project = req.project,
					model = req.model.model ~= "" and req.model.model or self.default_model,
					prompt = req.prompt,
				})
				self.app:run_event({
					TextDelta = {
						run = id,
						parent = json.null,
						delta = "Mobile reply: " .. req.prompt,
					},
				})
			elseif type(ev) == "table" and ev.Say ~= nil then
				self.app:run_event({
					TextDelta = {
						run = ev.Say.run,
						parent = json.null,
						delta = "\nMobile steer: " .. ev.Say.text,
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

	return host
end

t.screen("mobile fresh onboarding works end-to-end at phone width", function(app)
	app:fresh()
	app:phone()
	app:assert_route("Setup(Welcome)")
	app:assert_visible("Get started")
	app:assert_layout_clean()

	local host = make_host(app, { signed_in = false, pull_requests = true })

	-- Welcome -> ChatGPT model sign-in -> Continue -> Repos.
	app:click("Get started")
	app:assert_text("ChatGPT")
	app:assert_layout_clean()
	app:click("Continue with ChatGPT →")
	host:step()
	app:assert_visible("Continue")
	app:assert_layout_clean()
	app:click("Continue")
	app:assert_route("Setup(Repos)")
	app:assert_layout_clean()

	-- Load repos, type project name, pick repo, clone, and enter app.
	app:host_update({ Setup = { Repos = host.available_repos } })
	app:assert_text("acme/mobile")
	app:click("input-project-name")
	app:type("mobile-ws")
	app:click("setup-repo-0")
	app:assert_text("mobile-ws")
	app:assert_layout_clean()

	app:click("clone")
	host:step()
	app:assert_route("Setup(Ready)")
	app:assert_layout_clean()

	app:click("Skip to app")
	app:assert_route("NewRun")
	app:assert_text("mobile-ws")
	app:assert_layout_clean()
end)

t.screen("mobile scripted session creates, steers, switches via drawer, and cancels runs", function(app)
	app:fresh()
	app:phone()

	local host = make_host(app, {
		signed_in = true,
		pull_requests = true,
		projects = {
			{ id = "mobile-ws", name = "mobile-ws", repos = { { name = "acme/mobile", branch = "main" } } },
		},
	})
	host:push_catalog()

	-- Exit setup into NewRun.
	app:click("Get started")
	app:click("Continue")
	app:click("Skip for now")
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

	app:click("phone-new-run-btn")
	app:click("composer-input")
	app:type("Polish touch targets")
	app:click("composer-submit")
	host:step()
	app:assert_route('Run(RunId("mrun-2"))')
	app:assert_layout_clean()

	-- Open phone drawer via bottom More tab and select run 1.
	app:click("tab-more")
	app:assert_visible("phone-drawer-panel")
	app:assert_visible("drawer-nav-run-mrun-1")
	app:assert_layout_clean()

	app:click("drawer-nav-run-mrun-1")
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

	app:click("run-stop-btn")
	host:step()
	app:assert_layout_clean()

	-- Open phone drawer via bottom More tab to switch to run 2.
	app:click("tab-more")
	app:assert_visible("drawer-nav-run-mrun-2")
	app:click("drawer-nav-run-mrun-2")
	app:assert_route('Run(RunId("mrun-2"))')
	app:assert_text("Mobile reply: Polish touch targets")
	app:assert_layout_clean()
end)

t.screen("mobile More menu navigates to repos, plugins, history, and models with back", function(app)
	app:phone()
	local targets = {
		{ key = "more-repos", route = "Repositories" },
		{ key = "more-plugins", route = "Plugins" },
		{ key = "more-history", route = "History" },
		{ key = "more-models", route = "Models" },
	}
	for _, item in ipairs(targets) do
		app:open("more")
		app:assert_visible(item.key)
		app:assert_layout_clean()
		app:click(item.key)
		app:assert_route(item.route)
		app:assert_layout_clean()
		app:click("btn-back")
		app:assert_route("More")
		app:assert_layout_clean()
	end
end)

t.screen("mobile issues, ask, plugins, models, and runs screens work cleanly", function(app)
	app:phone()
	app:open("issues")
	app:assert_visible("issue-is-14cd")
	app:assert_layout_clean()
	app:click("issue-is-14cd")
	app:assert_route('Issue { issue: "is-14cd" }')
	app:assert_layout_clean()

	for _, name in ipairs({ "inbox", "runs", "ask", "land", "compare", "plan", "models", "plugins" }) do
		app:open(name)
		app:assert_layout_clean()
	end
end)
