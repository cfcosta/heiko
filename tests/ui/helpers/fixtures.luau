-- Shared host payloads and seeding for `tests/ui/*.luau` (`require("fixtures")`).
local ui = require("ui")

local fixtures = {}

-- Identity and scope come from the host. Test labels are used only
-- when assembling fixtures, so actions must address a distinct value.
local ids = {
    ["docbert"]="0199b283-f06a-722b-8c75-476700ee1001",
    ["homelab"]="0199b283-f06a-722b-8c75-476700ee1002",
    ["triage-bot"]="0199b283-f06a-722b-8c75-476700ee0000",
    ["release-bot"]="0199b283-f06a-722b-8c75-476700ee0001",
    ["pr-triage"]="0199b283-f06a-722b-8c75-476700ee0002",
    ["alpha"]="0199b283-f06a-722b-8c75-476700ee0003",
    ["beta"]="0199b283-f06a-722b-8c75-476700ee0004",
    ["gamma"]="0199b283-f06a-722b-8c75-476700ee0005",
    ["triage-bot-alpha"]="0199b283-f06a-722b-8c75-476700ee0006",
    ["triage-bot-beta"]="0199b283-f06a-722b-8c75-476700ee0007",
    ["triage-bot-pending"]="0199b283-f06a-722b-8c75-476700ee0008",
}
function fixtures.actor(name)
    return assert(ids[name], "unknown agent fixture " .. name)
end

function fixtures.scope(name)
    return "agent-" .. fixtures.actor(name)
end


local empty = json.decode("[]")
fixtures.empty = empty

local function with(defaults, fields)
	for key, value in pairs(fields or {}) do
		defaults[key] = value
	end
	return defaults
end

-- Host catalogs use a personal entry and agent data keyed by stable UUID.
function fixtures.owners(entries)
	local owners = { personal = { name = "Personal", data = {} }, agents = {} }
	for _, entry in ipairs(entries) do
		local info = { name = entry.name or entry.id, data = entry.data or {} }
		if entry.id == "personal" then
			owners.personal = info
		else
			local id = assert(string.match(entry.id, "^agent%-(.+)$"), "expected agent owner ID")
			assert(owners.agents[id] == nil, "duplicate agent in catalog fixture")
			owners.agents[id] = info
		end
	end
	return owners
end

-- A catalog with fields supplied by the test.
function fixtures.catalog(fields)
	return {
		Catalog = with({
			person = "",
			plugins = empty,
			slots = empty,
			jobs = empty,
			maintenance = {},
			plugin_data = {},
			settings = { defaults = {}, overrides = {} },
			repos = empty,
			store = { path = "", size = "", sample_query = "" },
			pull_requests = false,
			models = {
				options = empty,
				settings = {
					composer = { model = "", effort = "auto", speed = "standard" },
					hidden = empty,
					app_model = { kind = "auto" },
					plugin_models = {},
				},
				infer_plugins = empty,
				unready = empty,
				access = { label = "", signed_in = false, providers = empty },
			},
		}, fields),
	}
end

function fixtures.owner_catalog(entries)
	return fixtures.catalog({ owners = fixtures.owners(entries) })
end

-- Publishes a catalog with one plugin that has a UI and this data.
function fixtures.publish_plugin(app, name, description, data)
	app:host_update(fixtures.catalog({
		plugins = { { name = name, description = description, ui = true } },
		slots = empty,
		plugin_data = { [name] = data },
	}))
end

-- A run's full state: a fresh root run with `fields` laid over it.
function fixtures.run(fields)
	return with({
		agent = "coder",
		turn = 1,
		items = empty,
		plan = empty,
		limits = { elapsed = { secs = 0, nanos = 0 } },
		usage = { tokens = 0, cost = 0, plugin_cost = 0 },
		context = { used = 0 },
		plugins = empty,
		children = empty,
		origin = "Root",
		started = "just now",
		log = empty,
		cost_before = 0,
	}, fields)
end

-- A running run titled by its id.
function fixtures.live_run(id, owner)
	return fixtures.run({
		id = id,
		title = id,
		model = "gpt-6-luna",
		owner = owner,
		status = "Running",
	})
end

function fixtures.outputs_owner(meta)
	return {
		id = "personal",
		name = "Personal",
		data = { ["heiko-outputs"] = meta or { outputs = empty } },
	}
end

-- A finished run titled by its id that handed over `outputs`.
function fixtures.outputs_run(id, owner, outputs)
	return fixtures.run({
		id = id,
		title = id,
		model = "test",
		owner = owner,
		status = { Finished = "Stop" },
		plugin_states = {
			["heiko-luau-plugins"] = {
				plugins = {
					["heiko-outputs"] = {
						state = { outputs = outputs },
						view = {},
						logs = empty,
						errors = empty,
						flags = {},
					},
				},
			},
		},
	})
end

-- Fresh clients start in Personal. Alpha is its display name in these fixtures.
function fixtures.seed_alpha(app)
	app:seed_catalog({
		owners = fixtures.owners({
			{ id = "personal", name = "Alpha" },
		}),
	})
end

function fixtures.seed_alpha_beta(app)
	app:seed_catalog({
		owners = fixtures.owners({
			{ id = fixtures.scope("beta"), name = "Beta" },
			{ id = "personal", name = "Alpha" },
		}),
	})
end

function fixtures.seed_waiting(app, id, title, prompt)
	app:seed_run({
		id = id,
		title = title,
		owner = "personal",
		status = "waiting",
		prompt = prompt,
	})
end

-- The host's answer to a New run request: the run it asked for.
function fixtures.answer_new_run(app, ask)
	app:seed_run({
		id = "reply-" .. ask.prompt, title = ask.prompt, owner = ask.owner, checkout = ask.checkout,
		model = ask.model.model, prompt = ask.prompt, request = ask.request,
	})
end

function fixtures.active_package(name, origin)
	return { kind = "active", declaration = { name = name }, origin = origin or { source = "user" } }
end

return fixtures
