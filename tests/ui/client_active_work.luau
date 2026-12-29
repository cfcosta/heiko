-- Ported shared Active work screen (#328).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local make_catalog = fixtures.owner_catalog
local click_button, has_text, require_client_root =
	ui.click_button, ui.has_text, ui.assert_default_root

local TRANSCRIPT_SECRET = "SECRET_TRANSCRIPT_SHOULD_NOT_APPEAR_ON_ACTIVE"
local empty = json.decode("[]")

local function text_index(app, needle, min_x)
	for index, el in ipairs(app:elements()) do
		if el.text == needle and (min_x == nil or el.x >= min_x) then
			return index
		end
	end
	return nil
end

-- Compact rows put their controls before the caption. Target the
-- actual title when opening, even though every row has the same title.
local function click_row(app, context, label, min_x)
	local elements = app:elements()
	local index = assert(text_index(app, context, min_x), "no row " .. context)
	local step = if label == "Shared run title" or min_x == nil then -1 else 1
	local limit = if step < 0 then 1 else #elements
	for i = index + step, limit, step do
		local el = elements[i]
		if el.kind == "button" and el.text == label and (min_x == nil or el.x >= min_x) then
			ui.click(app, el.id)
			return
		end
	end
	error("no " .. label .. " for " .. context)
end

local function make_run(id, title, owner, issue, status, with_unread_reply)
	local items = { { User = TRANSCRIPT_SECRET } }
	if with_unread_reply then
		table.insert(items, { Text = "reply:" .. TRANSCRIPT_SECRET })
	end
	return fixtures.run({
		id = id,
		title = title,
		model = "test",
		owner = owner,
		issue = issue,
		status = status,
		items = items,
	})
end

local function seed_cross_owner(app)
	app:host_update(make_catalog({
		{ id = "personal", name = "alpha" },
		{ id = fixtures.scope("beta"), name = "beta" },
	}))
	app:host_update({
		Run = make_run(
			"beta-wait",
			"Shared run title",
			fixtures.scope("beta"),
			"#42",
			{ Finished = { Error = "needs attention" } },
			true
		),
	})
	app:host_update({
		Run = make_run("alpha-work", "Shared run title", "personal", "#10", "Running", false),
	})
	app:host_update({
		Run = make_run("beta-work", "Shared run title", fixtures.scope("beta"), "#22", "Running", false),
	})
	app:host_update({
		Run = make_run("alpha-idle", "Shared run title", "personal", "#30", { Finished = "Stop" }, false),
	})
	app:host_update({
		Run = make_run("beta-idle", "Shared run title", fixtures.scope("beta"), "#99", { Finished = "Stop" }, false),
	})
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_active_work " .. mode .. " orders lanes, moves run to waiting, opens by semantic ID, preserves Back and NewRun owner",
		function(app)
			app[mode](app)
			local min_x = mode == "desktop" and 244 or nil
			app:open("client-inbox-unloaded")
			app:open("client-active")
			seed_cross_owner(app)
			app:take_events()
			require_client_root(app)
			app:assert_route("Active")
			app:assert_layout_clean()

			-- Transcript content must never appear in the Active work projection.
			t.equal(has_text(app, TRANSCRIPT_SECRET, nil), false, "transcript omitted from Active work")

			-- Lane order: Needs you -> Working -> Idle, with workspace and issue context.
			local pos_wait = text_index(app, "Needs you (1)", min_x)
			local pos_work = text_index(app, "Working (2)", min_x)
			local pos_idle = text_index(app, "Idle (2)", min_x)
			assert(pos_wait ~= nil and pos_work ~= nil and pos_idle ~= nil, "expected all three lanes")
			assert(pos_wait < pos_work, "Needs you must appear before Working")
			assert(pos_work < pos_idle, "Working must appear before Idle")
			t.equal(has_text(app, "beta · #42", min_x), true, "workspace and issue context rendered")
			t.equal(has_text(app, "alpha · #10", min_x), true, "second workspace and issue context rendered")

			-- Move alpha-work to waiting (Interrupted -> Needs you).
			app:host_update({
				Run = make_run("alpha-work", "Shared run title", "personal", "#10", "Interrupted", false),
			})
			app:assert_layout_clean()
			local moved_wait = text_index(app, "Needs you (2)", min_x)
			local moved_work = text_index(app, "Working (1)", min_x)
			assert(moved_wait ~= nil and moved_work ~= nil and moved_wait < moved_work, "moved run entered Needs you")

			-- Open beta-idle (despite identical titles across owners).
			click_row(app, "beta · #99", "Shared run title", min_x)
			app:assert_route('Run(RunId("beta-idle"))')

			-- Navigating to NewRun inherits the opened run's owner (beta).
			if mode == "desktop" then click_button(app, "More") end
			click_button(app, "New run")
			app:assert_route("NewRun")
			ui.click(app, "composer-input")
			app:type("follow up")
			ui.click(app, "composer-submit")
			local launched = ui.events(app, "NewRun")
			t.equal(#launched, 1, "NewRun emitted once")
			t.equal(launched[1].owner, fixtures.scope("beta"), "NewRun destination inherits beta workspace")
		end
	)
end

t.screen("client_active_work close and late status update do not resurrect closed rows", function(app)
	app:desktop()
	app:open("client-inbox-unloaded")
	app:open("client-active")
	seed_cross_owner(app)
	app:take_events()
	require_client_root(app)
	app:assert_route("Active")
	app:assert_layout_clean()

	-- Stop a live run emits Cancel.
	click_row(app, "beta · #22", "Stop", 244)
	local stop_events = app:take_events()
	t.equal(#stop_events, 1, "Stop emits one event")
	assert(stop_events[1].Cancel ~= nil, "expected Cancel event")
	t.equal(stop_events[1].Cancel.run, "beta-work")

	-- Close a finished run emits CloseRun and removes the row.
	click_row(app, "beta · #42", "Close", 244)
	local close_events = app:take_events()
	t.equal(#close_events, 1, "Close emits one event")
	assert(close_events[1].CloseRun ~= nil, "expected CloseRun event")
	t.equal(close_events[1].CloseRun.run, "beta-wait")
	t.equal(has_text(app, "beta · #42", 244), false, "closed row removed from Active work")

	-- Late status update cannot resurrect the closed row or navigate away.
	app:host_update({
		Run = make_run("beta-wait", "Shared run title", fixtures.scope("beta"), "#42", "Running", false),
	})
	app:assert_route("Active")
	t.equal(has_text(app, "beta · #42", 244), false, "late update must not resurrect closed row")
	ui.quiet(app)

	-- Removing an owner from the roster also removes their remaining rows.
	app:host_update(make_catalog({
		{ id = "personal", name = "alpha" },
	}))
	app:assert_route("Active")
	t.equal(has_text(app, "beta · #99", 244), false, "removed owner idle run removed")
	t.equal(has_text(app, "beta · #22", 244), false, "removed owner live run removed")
	t.equal(has_text(app, "alpha · #10", 244), true, "remaining owner run remains")
	app:assert_layout_clean()
end)

t.screen("client_active_work opens directly on bundled client root and preserves empty state", function(app)
	app:desktop()
	app:open("client-inbox-unloaded")
	app:open("client-active")
	app:host_update(make_catalog({
		{ id = "personal", name = "heiko" },
	}))
	require_client_root(app)
	app:assert_route("Active")
	t.equal(has_text(app, "No sessions are open.", 244), true, "empty state copy shown")
	app:assert_layout_clean()
end)
