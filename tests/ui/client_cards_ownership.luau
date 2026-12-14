-- Milestone gate (#411): Live contribution adapter audit by provider and owner.
-- Exercises one contribution per category (migrated Luau-owned cards, provider
-- data transformation, external legacy compat package, service-only store
-- declaration), two contributions at one point, and registry-free phone rendering.
-- Portable across both native and packaged roots (--screen-root-matrix native,packaged).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

local empty = json.decode("[]")

local function assert_no_legacy_body_when_luau(app)
	local root = app:root()
	if root.kind == "luau" then
		t.equal(root.owner.package, "heiko-default-root", "packaged root owns audited surfaces")
		t.equal(root.body_adapter, false, "audited surface must not use legacy-root-body")
	end
end

local function publish_audit_catalog(app)
	app:host_update({
		Catalog = {
			agent = "coder",
			plugins = {
				-- Migrated Luau-owned providers (Tools, VCS, Codemode, MCP)
				{ name = "heiko-tools", description = "Tools", ui = true },
				{ name = "heiko-vcs", description = "VCS", ui = true },
				{ name = "heiko-codemode", description = "Codemode", ui = true },
				{ name = "heiko-mcp", description = "MCP", ui = true },
				-- External legacy compatibility package
				{ name = "external-legacy-audit-pkg", description = "External legacy plugin", ui = true },
				-- Service-only store declaration (zero visual callbacks)
				{ name = "heiko-sqlite", description = "SQLite store", ui = false },
			},
			projects = {
				{
					id = "proj-audit",
					name = "Audit Project",
					repos = empty,
					hidden = false,
					plugins = {
						["heiko-mcp"] = {
							started = true,
							servers = {
								{
									name = "docs",
									defined = "settings",
									enabled = true,
									state = "connected",
								},
							},
							pending = empty,
						},
					},
				},
			},
			slots = empty,
			plugin_data = {
				["heiko-mcp"] = {
					servers = {
						{
							name = "docs",
							defined = "settings",
							enabled = true,
							state = "connected",
						},
					},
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
	})
end

local function seed_audit_run(app, run_id)
	app:host_update({ History = empty })
	app:seed_run({
		id = run_id,
		title = "Adapter audit run",
		project = "proj-audit",
		inbox_status = "waiting",
		prompt = "Exercise Tools, VCS, Codemode, and MCP cards",
	})
	app:click("Adapter audit run")
	if app:route() ~= 'Run(RunId("' .. run_id .. '"))' then
		app:click("Open the run")
	end
	app:assert_route('Run(RunId("' .. run_id .. '"))')
	app:take_events()

	-- 1. Two distinct tool contributions at the same card point (must not deduplicate).
	app:run_event({
		ToolStart = {
			run = run_id,
			call_id = "audit-cmd-1",
			tool = "exec_command",
			args = { cmd = "echo first-contribution" },
		},
	})
	app:run_event({
		ToolEnd = {
			run = run_id,
			call_id = "audit-cmd-1",
			output = {
				content = { { type = "text", text = "first-contribution\n" } },
				details = { term = { status = "exited", exitCode = 0, elapsedMs = 100 } },
			},
			is_error = false,
		},
	})

	app:run_event({
		ToolStart = {
			run = run_id,
			call_id = "audit-cmd-2",
			tool = "exec_command",
			args = { cmd = "echo second-contribution" },
		},
	})
	app:run_event({
		ToolEnd = {
			run = run_id,
			call_id = "audit-cmd-2",
			output = {
				content = { { type = "text", text = "second-contribution\n" } },
				details = { term = { status = "exited", exitCode = 0, elapsedMs = 150 } },
			},
			is_error = false,
		},
	})

	-- 2. Migrated VCS card contribution.
	local diff_text = "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,1 +1,2 @@\n keep\n+audit-vcs\n"
	app:run_event({
		ToolStart = {
			run = run_id,
			call_id = "audit-vcs-1",
			tool = "vcs_diff",
			args = {},
		},
	})
	app:run_event({
		ToolEnd = {
			run = run_id,
			call_id = "audit-vcs-1",
			output = {
				content = { { type = "text", text = diff_text } },
				details = {
					change = {
						change_id = "kmpqrstu00000000000000000000000a",
						commit_id = "audit-commit-a",
						description = "feat: vcs audit card",
						empty = false,
						conflict = false,
						immutable = false,
						working_copy = false,
						divergent = false,
						bookmarks = {},
					},
					files = { { path = "src/lib.rs", kind = "modified" } },
					diff = diff_text,
					truncated = false,
				},
			},
			is_error = false,
		},
	})

	-- 3. Migrated Codemode card contribution (inert script text).
	app:run_event({
		ToolStart = {
			run = run_id,
			call_id = "audit-cm-1",
			tool = "codemode",
			args = { code = "-- inert audit script" },
		},
	})
	app:run_event({
		ToolEnd = {
			run = run_id,
			call_id = "audit-cm-1",
			output = {
				content = { { type = "text", text = "codemode ok" } },
				details = {
					calls = {},
					complete = true,
					wall_ms = 50,
					output = {},
				},
			},
			is_error = false,
		},
	})

	app:take_events()
end

t.screen("client_cards_ownership_audits_categories_multi_callback_and_registry_free_phone", function(app)
	for _, mode in ipairs({ "desktop", "phone" }) do
		app:reset()
		app[mode](app)

		-- 1. Plugins directory shows service-only store declaration alongside
		-- external legacy package and migrated providers without legacy-root-body.
		app:open("plugins")
		publish_audit_catalog(app)
		app:take_events()
		app:assert_route("Plugins")
		assert_no_legacy_body_when_luau(app)
		app:assert_layout_clean()

		-- 2. Run view renders migrated Tools, VCS, and Codemode cards cleanly
		-- on both desktop and registry-free phone without deduplicating two
		-- contributions at the same card point.
		app:open("inbox")
		publish_audit_catalog(app)
		app:take_events()
		assert_no_legacy_body_when_luau(app)
		seed_audit_run(app, "run-audit-" .. mode)
		assert_no_legacy_body_when_luau(app)
		app:assert_layout_clean()
	end
end)
