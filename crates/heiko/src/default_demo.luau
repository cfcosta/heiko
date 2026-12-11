-- Built-in Luau scripted demo host for `heiko --demo`.
--
-- Custom scripts passed via `heiko --demo-script <path>` follow this exact
-- contract: return a table with `init(demo)` and `on_event(demo, event)`.

local state = {
	signed_in = true,
	pull_requests = true,
	default_model = "gpt-6.2-sol",
	models = {
		{ id = "gpt-6.2-sol", name = "GPT-6.2 Sol", provider = "ChatGPT", context = 272000 },
		{ id = "gpt-5.4", name = "GPT-5.4", provider = "ChatGPT", context = 256000 },
	},
	projects = {
		{
			id = "acme-app",
			name = "acme-app",
			repos = {
				{ name = "acme/api", branch = "main" },
				{ name = "acme/web", branch = "main" },
			},
		},
		{
			id = "docs",
			name = "docs",
			repos = {
				{ name = "acme/docs", branch = "main" },
			},
		},
	},
	available_repos = {
		{ name = "acme/api", description = "Core HTTP API", branch = "main", selected = false },
		{ name = "acme/web", description = "Web dashboard", branch = "main", selected = false },
		{ name = "acme/docs", description = "Product docs", branch = "main", selected = false },
	},
	next_run = 3,
}

local function push_catalog(demo)
	demo.seed_catalog({
		signed_in = state.signed_in,
		chatgpt_connected = state.signed_in,
		pull_requests = state.pull_requests,
		default_model = state.default_model,
		models = state.models,
		projects = state.projects,
	})
end

local M = {}

function M.init(demo)
	push_catalog(demo)

	demo.seed_run({
		id = "demo-1",
		title = "Add rate limiting to HTTP gateway",
		project = "acme-app",
		model = state.default_model,
		prompt = "Add per-token rate limiting to the HTTP gateway with a 100 req/min default.",
	})
	demo.run_event({
		TextDelta = {
			run = "demo-1",
			parent = nil,
			delta = "Implemented a token-bucket middleware in `gateway/ratelimit.rs` with 100 req/min default and burst support. All unit tests pass.",
		},
	})

	demo.seed_run({
		id = "demo-2",
		title = "Audit API docs for v2 endpoints",
		project = "docs",
		model = "gpt-5.4",
		prompt = "Check the v2 endpoint docs against the current OpenAPI schema.",
	})
	demo.run_event({
		TextDelta = {
			run = "demo-2",
			parent = nil,
			delta = "Compared 14 v2 endpoints against `openapi.yaml`. Found 2 missing pagination parameters in `/v2/runs` and updated the examples.",
		},
	})

	demo.navigate("run:demo-1")
end

function M.on_event(demo, ev)
	if type(ev) == "table" and ev.PluginAct ~= nil and ev.PluginAct.plugin == "heiko-chatgpt" then
		state.signed_in = true
		push_catalog(demo)
	elseif ev == "RefreshRepos" then
		demo.host_update({
			Setup = { Repos = state.available_repos },
		})
	elseif type(ev) == "table" and ev.CloneRepos ~= nil then
		local req = ev.CloneRepos
		local project_name = (type(req.into) == "table" and req.into.New) or "acme"
		local cloned = {}
		for _, repo_name in ipairs(req.repos) do
			demo.host_update({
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
			table.insert(state.projects, {
				id = project_name,
				name = project_name,
				repos = cloned,
			})
			push_catalog(demo)
		end
	elseif type(ev) == "table" and ev.SetDefaultModel ~= nil then
		state.default_model = ev.SetDefaultModel.choice.model
		push_catalog(demo)
	elseif type(ev) == "table" and ev.NewRun ~= nil then
		local req = ev.NewRun
		local id = "demo-" .. tostring(state.next_run)
		state.next_run = state.next_run + 1
		local model = (req.model ~= nil and req.model.model ~= "") and req.model.model or state.default_model
		demo.seed_run({
			id = id,
			title = req.prompt,
			project = req.project,
			model = model,
			prompt = req.prompt,
			-- Echoed so the interface opens the run it asked for.
			request = req.request,
		})
		demo.run_event({
			TextDelta = {
				run = id,
				parent = nil,
				delta = "Working on: " .. req.prompt,
			},
		})
		demo.navigate("run:" .. id)
	elseif type(ev) == "table" and ev.Say ~= nil then
		demo.run_event({
			TextDelta = {
				run = ev.Say.run,
				parent = nil,
				delta = "\nAcknowledged: " .. ev.Say.text,
			},
		})
	elseif type(ev) == "table" and ev.Cancel ~= nil then
		demo.run_event({
			RunEnd = {
				run = ev.Cancel.run,
				parent = nil,
				stop = "Cancelled",
				cost = 0,
			},
		})
	end
end

return M
