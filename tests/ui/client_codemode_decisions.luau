-- Ported codemode module selection and trusted promotion decisions (#380).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.has_text, ui.assert_default_root

local empty = json.decode("[]")
local VER_A1 = "deadbeef11111111111111111111111111111111111111111111111111111111"
local VER_A2 = "2222222222222222222222222222222222222222222222222222222222222222"
local VER_B1 = "deadbeef99999999999999999999999999999999999999999999999999999999"
local REPO_KEY = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
local SOURCE_A1 = "return { marker = 'INERT_SOURCE_A1' }"
local SOURCE_A2 = "return { marker = 'INERT_SOURCE_A2' }"
local SOURCE_A2_REPLACED = "return { marker = 'REPLACED_CANDIDATE_V2' }"

local function codemode_acts(events)
	local out = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.PluginAct ~= nil and ev.PluginAct.plugin == "heiko-codemode" then
			table.insert(out, ev.PluginAct.action)
		end
	end
	return out
end

local function make_catalog()
	return {
		Catalog = {
			agent = "coder",
			plugins = empty,
			projects = {
				{
					id = "proj-a",
					name = "Project A",
					repos = empty,
					hidden = false,
					plugins = {},
				},
			},
			repos = empty,
			open_projects = empty,
			closed_runs = empty,
			store = { path = "", size = "", sample_query = "" },
			pull_requests = false,
			checkout = "Unknown",
			models = {
				options = empty,
				settings = { hidden = empty },
				agents = empty,
				access = { label = "", signed_in = false },
			},
		},
	}
end

local function make_live_run(id, project, codemode_state)
	return {
		Run = {
			id = id,
			project = project,
			title = id,
			agent = "coder",
			model = "gpt-6-luna",
			status = "Running",
			turn = 1,
			items = empty,
			plan = empty,
			limits = { elapsed = { secs = 0, nanos = 0 } },
			usage = { tokens = 0, cost = 0, plugin_cost = 0 },
			context = { used = 0 },
			plugins = empty,
			plugin_states = if codemode_state ~= nil then { ["heiko-codemode"] = codemode_state } else {},
			children = empty,
			origin = "Root",
			started = "just now",
			log = empty,
			cost_before = 0,
			heads = {},
		},
	}
end

local function make_def(name, version, source)
	return {
		name = name,
		version = version,
		source = source,
		signatures = {},
		dependencies = {},
	}
end

local function make_promo(req_id, owner, name, version, source, digest)
	local root = make_def(name, version, source)
	return {
		op = "requested",
		id = req_id,
		owner = owner,
		repository_scope = "org/app",
		repository_key = REPO_KEY,
		root = root,
		versions = { [version] = root },
		tests = empty,
		digest = digest,
	}
end

local function folded_codemode(run_id, state)
	return {
		PluginFolded = {
			run = run_id,
			plugin = "heiko-codemode",
			state = state,
			effects = empty,
		},
	}
end

t.screen(
	"client_codemode_decisions_select_decline_and_trusted_approve",
	function(app)
		app:desktop()
		app:open("client-inbox")
		require_client_root(app)
		app:take_events()

		app:host_update(make_catalog())
		app:host_update(make_live_run("run-a", "proj-a", {
			store = { cursor = "page-2" },
			writes = 1,
			modules = {
				selected = { helper = VER_A2 },
				versions = {
					[VER_A1] = make_def("helper", VER_A1, SOURCE_A1),
					[VER_A2] = make_def("helper", VER_A2, SOURCE_A2),
				},
				tests = {},
			},
			repository_pins = {},
			promotions = {
				make_promo("req-decline", "run-a", "helper", VER_A1, SOURCE_A1, "digest-decline-1"),
				make_promo("req-approve", "run-a", "helper", VER_A2, SOURCE_A2, "digest-approve-1"),
			},
		}))
		app:host_update(make_live_run("run-b", "proj-a", {
			store = {},
			writes = 0,
			modules = {
				selected = { helper = VER_B1 },
				versions = {
					[VER_B1] = make_def("helper", VER_B1, SOURCE_A1),
				},
				tests = {},
			},
			repository_pins = {},
			promotions = empty,
		}))
		click_button(app, "run-a")
		app:assert_route('Run(RunId("run-a"))')
		app:take_events()

		-- Select VER_A1 in run-a (identical short label to run-b's VER_B1).
		local select_btn = find_button(app, "Select version")
		assert(select_btn ~= nil, "Inspector shows Select version button")
		click_button(app, "Select version")
		local sel_acts = codemode_acts(app:take_events())
		t.equal(#sel_acts, 1, "selecting emits exactly one heiko-codemode Select act")
		t.equal(sel_acts[1].action, "select", "action kind is select")
		t.equal(sel_acts[1].run, "run-a", "select targets run-a")
		t.equal(sel_acts[1].name, "helper", "select targets helper")
		t.equal(sel_acts[1].version, VER_A1, "select pins full exact version")

		-- Decline first promotion directly.
		click_button(app, "Decline")
		local dec_acts = codemode_acts(app:take_events())
		t.equal(#dec_acts, 1, "declining emits exactly one Promote act")
		t.equal(dec_acts[1].action, "promote", "action kind is promote")
		t.equal(dec_acts[1].request_id, "req-decline", "decline targets req-decline")
		t.equal(dec_acts[1].decision, "declined", "decision is declined")

		-- Open trusted review for second promotion and approve via native slot.
		click_button(app, "Review promotion")
		local approve_btn = find_button(app, "Approve promotion")
		assert(approve_btn ~= nil, "Trusted native review slot renders Approve promotion")
		app:assert_hittable(approve_btn.id)
		click_button(app, "Approve promotion")

		local app_acts = codemode_acts(app:take_events())
		t.equal(#app_acts, 1, "approving emits exactly one Promote act")
		t.equal(app_acts[1].action, "promote", "action kind is promote")
		t.equal(app_acts[1].run, "run-a", "approve targets run-a")
		t.equal(app_acts[1].request_id, "req-approve", "approve targets req-approve")
		t.equal(app_acts[1].decision, "approved", "decision is approved")

		-- Redraw/remount via phone resize MUST NOT emit repeated approvals.
		t.equal(find_button(app, "Approve promotion"), nil, "Approve button disappears after approval")
		app:phone()
		app:desktop()
		t.equal(#codemode_acts(app:take_events()), 0, "redraw/remount emits no repeated approval")
	end
)

t.screen(
	"client_codemode_decisions_blocks_replaced_candidate_and_withdrawn_grant",
	function(app)
		app:desktop()
		app:open("client-inbox")
		require_client_root(app)
		app:take_events()

		app:host_update(make_catalog())
		app:host_update(make_live_run("run-a", "proj-a", {
			store = {},
			writes = 0,
			modules = { selected = {}, versions = {}, tests = {} },
			repository_pins = {},
			promotions = {
				make_promo("req-1", "run-a", "helper", VER_A2, SOURCE_A2, "digest-v1"),
			},
		}))

		-- Open trusted review for v1, then replace candidate with v2.
		click_button(app, "Review promotion")
		assert(find_button(app, "Approve promotion") ~= nil, "review slot opened for v1")

		app:host_update(make_live_run("run-a", "proj-a", {
			store = {},
			writes = 0,
			modules = { selected = {}, versions = {}, tests = {} },
			repository_pins = {},
			promotions = {
				make_promo("req-1", "run-a", "helper", VER_A2, SOURCE_A2_REPLACED, "digest-v2"),
			},
		}))

		-- Candidate replacement invalidates open review and emits zero events.
		t.equal(find_button(app, "Approve promotion"), nil, "replaced candidate invalidates open review")
		t.equal(#codemode_acts(app:take_events()), 0, "candidate replacement emits no promotion")
		t.equal(has_text(app, "INERT_SOURCE_A2"), false, "old candidate source is no longer shown")

		-- Withdraw grant completely.
		app:host_update(make_live_run("run-a", "proj-a", {
			store = {},
			writes = 0,
			modules = { selected = {}, versions = {}, tests = {} },
			repository_pins = {},
			promotions = empty,
		}))
		t.equal(find_button(app, "Review promotion"), nil, "withdrawn grant removes review trigger")
		t.equal(#codemode_acts(app:take_events()), 0, "withdrawn grant emits no promotion")
	end
)
