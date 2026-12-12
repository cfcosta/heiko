-- Model files by identity. Filtered row numbers are transient and may name a
-- different file on the next click.
local t = require("heiko").test
local g = t.gen
local project = "heiko-agent"
local repos = { "all", project, "heiko-plugins" }
local runs = { "all", "retry-after", "rotation-jitter", "mutants-triage" }
local files = {
	{ project, "crates/heiko-ai/src/retry.rs", { "retry-after" } },
	{ project, "crates/heiko-ai/src/ws/io/driver.rs", { "rotation-jitter" } },
	{ project, "crates/heiko-ai/tests/retry_after.rs", { "retry-after", "mutants-triage" } },
	{ "heiko-plugins", "plugins/heiko-checks/init.luau", { "mutants-triage" } },
}

local function click(app, id)
	app:assert_hittable(id)
	app:click(id)
end

local function start(app, mode)
	app[mode](app)
	app:open("workspace-clean")
	app:take_events()
	return { app = app, mode = mode, repo = "all", run = "all", selected = 1 }
end

local function visible(m)
	local list = {}
	for n, f in ipairs(files) do
		if (m.repo == "all" or m.repo == f[1]) and (m.run == "all" or table.find(f[3], m.run)) then
			table.insert(list, n)
		end
	end
	return list
end

local function verify(m)
	local app = m.app
	app:assert_route("Workspace")
	app:assert_layout_clean()
	t.equal(#app:take_events(), 0)
	local chosen = files[m.selected]
	t.equal(app:workspace_selection(), {
		project = project,
		repo = m.repo == "all" and json.null or m.repo,
		run = m.run == "all" and json.null or m.run,
		file = chosen and { chosen[1], chosen[2] } or json.null,
	})
	local rows, expanded, empty = {}, {}, false
	for _, el in ipairs(app:elements()) do
		if el.id:find("^ws%-combined%-file%-") then table.insert(rows, { el.id, el.text }) end
		if el.id:find("^ws%-combined%-full%-path%-") then table.insert(expanded, { el.id, el.text }) end
		if el.id == "ws-combined-no-matches" then empty = true end
	end
	local expected, open = {}, {}
	for i, n in ipairs(visible(m)) do
		local f = files[n]
		local path = if m.repo == "all" then f[1] .. "/" .. f[2] else f[2]
		table.insert(expected, { "ws-combined-file-" .. (i - 1), path })
		if n == m.selected then table.insert(open, { "ws-combined-full-path-" .. (i - 1), path }) end
	end
	t.equal(rows, expected)
	t.equal(expanded, open)
	t.equal(empty, #expected == 0)
	if empty then app:assert_hittable("ws-btn-clear-filters") end
end

local function filter(m, key, value)
	click(m.app, "ws-filter-" .. key .. "-" .. value)
	m[key] = value
	if not table.find(visible(m), m.selected) then m.selected = 0 end
end

local function clear(m)
	click(m.app, "ws-btn-clear-filters")
	m.repo, m.run = "all", "all"
end

local function openRow(m, row)
	local n = visible(m)[row]
	local file = files[n]
	click(m.app, "ws-combined-file-" .. (row - 1))
	if m.selected == n then
		m.selected = 0
		return
	end
	m.selected = n
	if n == 1 then return end -- the fixture caches retry.rs
	local events = m.app:take_events()
	t.equal(#events, 1)
	local ask = events[1].LoadProjectWorkspaceFileDiff
	t.equal({ ask.project, ask.repo, ask.path }, { project, file[1], file[2] })
	local reply = { project = project, repo = file[1], path = file[2], error = "offline" }
	reply.diff_key = { "stale trunk", "stale merge" }
	m.app:host_update({ ProjectWorkspaceFileDiff = reply })
	m.app:assert_visible("ws-combined-diff-loading")
	reply.diff_key = ask.diff_key
	m.app:host_update({ ProjectWorkspaceFileDiff = reply })
	m.app:assert_visible("ws-combined-diff-failed")
end

for _, mode in ipairs({ "desktop", "phone" }) do
	for _, first in ipairs({ "repo", "run" }) do
		t.screen("workspace filter workflow on " .. mode .. " with " .. first .. " first", function(app)
			local m = start(app, mode)
			verify(m)
			for _, repo in ipairs(repos) do
				for _, run in ipairs(runs) do
					local second = first == "repo" and "run" or "repo"
					local pair = { repo = repo, run = run }
					filter(m, first, pair[first])
					verify(m)
					filter(m, second, pair[second])
					verify(m)
					if #visible(m) == 0 then
						clear(m)
					else
						openRow(m, 1)
					end
					verify(m)
				end
			end
		end)
	end
end

t.screen_machine("workspace filter workflow retains a visible selection by path across resize", {
	init = function(draw, app) return start(app, draw(g.sampled_from({ "desktop", "phone" }))) end,
	steps = 12,
	invariant = verify,
	rules = {
		repo = function(m, draw) filter(m, "repo", draw(g.sampled_from(repos))) end,
		run = function(m, draw) filter(m, "run", draw(g.sampled_from(runs))) end,
		clear = function(m)
			t.assume(#visible(m) == 0)
			clear(m)
		end,
		row = function(m, draw)
			local list = visible(m)
			t.assume(#list > 0)
			-- Collapse an expanded preview before accessing rows below it.
			local row = table.find(list, m.selected) or draw(g.integers({ min = 1, max = #list }))
			openRow(m, row)
		end,
		resize = function(m)
			m.mode = m.mode == "phone" and "desktop" or "phone"
			m.app[m.mode](m.app)
		end,
	},
}, { cases = 12 })
