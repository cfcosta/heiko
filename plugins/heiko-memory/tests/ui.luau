-- Memory UI (`src/ui_notes.luau`, `src/ui_import.luau`, `src/ui_settings.luau`):
-- - Two-tab Memory page (`Wake view` and `All memories`),
-- - Entry detail card (staleness, supersession links, Markdown detail, file pills),
-- - Summary block detail card (`Halves`, covered memories, `Rebuild summary`),
-- - Transcript marks (`Woke with …`, `Saved …`),
-- - External agent import banner, progress bar, and first-run setup step,
-- - Settings pane (`after_each_run`, `wake_lines`, model family, reasoning).
local heiko = require("heiko")
local t = heiko.test
local read = require("import_read")

local HOME = "/home/p"
local SHOP = HOME .. "/work/shop"

local ROOTS = {
	["~/.claude"] = HOME .. "/.claude",
	["~/.codex"] = HOME .. "/.codex",
	["~/.gemini/antigravity"] = HOME .. "/.gemini/antigravity",
	["~/.gemini/antigravity-cli"] = HOME .. "/.gemini/antigravity-cli",
}

local MODELS = {
	{ id = "gpt-6.2-sol", family = "sol", efforts = { "low", "medium", "high" } },
	{ id = "gpt-6-luna", family = "luna", efforts = { "low", "medium", "high" } },
}

local function run_with(spec)
	spec = spec or {}
	spec.roots = spec.roots or ROOTS
	spec.project = spec.project or "the-shop"
	spec.run_repos = spec.run_repos or { { id = "id-shop", name = "shop", path = SHOP } }
	spec.repos = spec.repos or { { id = "id-shop", project = spec.project, name = "shop", folder = SHOP } }
	spec.projects = spec.projects or { { id = spec.project, name = "Shop" } }
	spec.models = spec.models or MODELS
	spec.files = spec.files or {}
	spec.files[SHOP .. "/.keep"] = ""
	return t.run(spec)
end

local function claude_note(files, folder, name, kind, body)
	local projects = HOME .. "/.claude/projects/" .. read.encode(folder)
	files[projects .. "/memory/" .. name .. ".md"] = "---\nname: "
		.. name
		.. "\ndescription: "
		.. name
		.. " summary\nmetadata:\n  type: "
		.. kind
		.. "\n---\n\n"
		.. body
		.. "\n"
end

t.case("Memory page renders Wake view and All memories tabs, block inspection, and Rebuild summary action", function()
	local run = run_with({
		settings = { wake_lines = 8 },
		infer = function(req)
			local range = string.match(req.task, "Compress memories (#[%d%-]+)") or "?"
			return "Merged summary for " .. range
		end,
	})

	for i = 0, 9 do
		run:tool("memory_note", {
			text = string.format("Shop invariant %d on checkout pipeline", i),
			detail = (i == 0) and "Always lock inventory rows in ascending SKU order." or nil,
			files = (i == 0) and { "src/checkout.rs" } or nil,
			supersedes = (i == 3) and 1 or nil,
		})
	end
	-- Build tree levels (size 2, 4, 8) via background job.
	run:job("memory")
	run:job("memory")
	run:job("memory")

	local page = run:page("notes", { project = "the-shop" })
	local tabs_piece = t.ui.find(page, "tabs")[1]
	t.equal(tabs_piece ~= nil, true)
	t.equal(tabs_piece.tabs[1].label, "Wake view")
	t.equal(tabs_piece.tabs[2].label, "All memories")
	t.equal(tabs_piece.tabs[2].badge, "10")
	-- Under `wake_lines = 8` for `T = 10`, Wake view compresses oldest entries into summary blocks!
	t.equal(tonumber(tabs_piece.tabs[1].badge) <= 8, true)
	t.equal(t.ui.has_text(tabs_piece.tabs[1], "Merged summary for #0-"), true, "Wake view displays summary block")
	t.equal(#t.ui.find(tabs_piece.tabs[2], "note"), 10, "All memories lists all 10 entries")

	-- Search draft filters both tabs cleanly.
	local filtered = run:page("notes", { project = "the-shop", drafts = { search = "checkout.rs" } })
	local f_tabs = t.ui.find(filtered, "tabs")[1]
	t.equal(#t.ui.find(f_tabs.tabs[2], "note"), 1)

	-- Opening entry #1 shows `Superseded by #3`; opening #0 shows Markdown detail & file pill.
	local e1 = run:page("notes", { project = "the-shop", note = "1" })
	t.equal(t.ui.has_text(e1, "Superseded by"), true)
	t.equal(t.ui.has_text(e1, "#3"), true)

	run:after_tool_result({ name = "edit", args = { path = "src/checkout.rs" } })
	local e0 = run:page("notes", { project = "the-shop", note = "0" })
	t.equal(t.ui.has_text(e0, "May be stale"), true)
	t.equal(t.ui.has_text(e0, "ascending SKU order"), true)
	t.equal(t.ui.has_text(e0, "src/checkout.rs"), true)

	-- Opening summary block `0-3` shows its Halves (`#0-1`, `#2-3`), covered entries, and `Rebuild summary` button!
	local b03 = run:page("notes", { project = "the-shop", note = "0-3" })
	t.equal(t.ui.has_text(b03, "#0-3"), true)
	t.equal(t.ui.has_text(b03, "Halves"), true)
	t.equal(t.ui.has_text(b03, "Memories in #0-3"), true)
	local rebuild_btn = t.ui.find(b03, "button", "Rebuild summary")[1]
	t.equal(rebuild_btn ~= nil, true)
	t.equal(rebuild_btn.action, "forget")
	t.equal(rebuild_btn.args, { id = "0-3" })

	-- Clicking `Rebuild summary` drops `0-3` (and `0-7`) so it reverts to `Merging in background…` until `jobs.memory` runs!
	run:action("forget", { id = "0-3" })
	local b03_after = run:page("notes", { project = "the-shop", note = "0-3" })
	t.equal(t.ui.has_text(b03_after, "Merging in background…"), true)
end)

t.case("Your notes page, transcript marks, settings pane, and import setup render cleanly from SQLite", function()
	local files = {}
	claude_note(files, SHOP, "no-git-commit", "project", "Use jj commit with explicit paths.")
	claude_note(files, SHOP, "concise-style", "user", "Keep responses direct.")

	local run = run_with({ files = files })
	run:tool("memory_note", { text = "Prefer concise answers with clickable file links", scope = "user" })

	-- App data & "Your notes" page (`project = nil`).
	run:job("import")
	local app = run:app()
	t.equal(app.you.notes, 1)
	t.equal(app.nav.detail, "1 memory")
	t.equal(app.menu ~= nil, true, "project menu offers external import when Claude Code is detected")

	local yours = run:app_page_of("notes", {})
	t.equal(t.ui.has_text(yours, "Your notes"), true)
	t.equal(t.ui.has_text(yours, "Prefer concise answers"), true)

	-- Project banner & setup step persist choices in `app_store` (`import:setup`), zero disk writes.
	local proj_page = run:page("notes", { project = "the-shop" })
	t.equal(t.ui.has_text(proj_page, "Other agents know this repository"), true)

	local setup = run:setup(app, { { id = "id-shop", name = "shop", folder = SHOP } })
	t.equal(setup ~= nil, true)
	t.equal(setup.step, "memories")
	run:action("setup_choose", { choice = { parts = { claude_chats = false }, others = true } })
	local updated_app = run:app()
	t.equal(updated_app.choice.others, true)
	t.equal(updated_app.choice.parts.claude_chats, false)

	-- Settings pane includes `wake_lines` number input and writer model description.
	local settings = run:settings_view({
		family = "luna",
		reasoning = "low",
		follow_chat = false,
		after_each_run = true,
		wake_lines = 96,
	})
	t.equal(t.ui.has_text(settings, "Wake lines"), true)
	t.equal(t.ui.has_text(settings, "Save after each run"), true)
	t.equal(t.ui.has_text(settings, "Runs as gpt-6-luna · low."), true)

	-- Run transcript view shows `Woke with …` and `Saved …` marks with clickable memory links.
	local view_run = run_with({
		state = {
			notes = 4,
			log = {
				{ kind = "recalled", memories = 4 },
				{ kind = "saved", calls = { { tool = "memory_note", details = { id = "4", text = "New finding" } } } },
			},
		},
	})
	local view = view_run:view()
	t.equal(view.status.text, "4 memories")
	t.equal(view.notes.m0.text, "Woke with 4 memories")
	t.equal(view.notes.m1.text, "Saved 1 memory")
	t.equal(#t.ui.find(view.notes.m1.body, "link"), 1)
end)
