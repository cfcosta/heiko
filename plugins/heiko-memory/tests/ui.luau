-- Memory UI (`src/ui_notes.luau`, `src/ui_settings.luau`):
-- - Two-tab Memory page (`Wake view` and `All memories`),
-- - Entry detail card (staleness, supersession links, Markdown detail, file pills),
-- - Summary block detail card (`Halves`, covered memories, `Rebuild summary`),
-- - Transcript marks (`Woke with …`, `Saved …`),
-- - Settings pane (`after_each_run`, `wake_lines`, model family, reasoning).
local heiko = require("heiko")
local t = heiko.test
local support = require("test_support")


local function run_with(spec)
	spec = spec or {}
	spec.owner = spec.owner or "the-shop"
	spec.models = spec.models or support.MODELS
	return t.run(spec)
end

t.case("Memory page renders Wake view and All memories tabs, block inspection, and Rebuild summary action", function()
	local run = run_with({
		checkout = { name = "the-shop" },
		settings = { wake_lines = 8 },
		infer = function(req)
			return "Merged summary for " .. support.compress_range(req)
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

	local page = run:page("notes", { owner = "the-shop" })
	local tabs_piece = t.ui.find(page, "tabs")[1]
	t.equal(tabs_piece ~= nil, true)
	t.equal(tabs_piece.tabs[1].label, "Wake view")
	t.equal(tabs_piece.tabs[2].label, "All memories")
	t.equal(tabs_piece.tabs[2].badge, "10")
	-- Under `wake_lines = 8` for `T = 10`, Wake view compresses oldest entries into summary blocks!
	t.equal(tonumber(tabs_piece.tabs[1].badge) <= 8, true)
	t.equal(t.ui.has_text(tabs_piece.tabs[1], "Merged summary for #0-"), true, "Wake view displays summary block")
	local all_timeline = t.ui.find(tabs_piece.tabs[2], "timeline")[1]
	t.equal(all_timeline ~= nil, true, "All memories renders a chronological timeline")
	t.equal(#all_timeline.items, 10, "All memories lists all 10 entries")

	-- Search draft filters both tabs cleanly.
	local filtered = run:page("notes", { owner = "the-shop", drafts = { search = "checkout.rs" } })
	local f_tabs = t.ui.find(filtered, "tabs")[1]
	local f_timeline = t.ui.find(f_tabs.tabs[2], "timeline")[1]
	t.equal(f_timeline ~= nil, true)
	t.equal(#f_timeline.items, 1)

	-- Opening entry #1 shows `Superseded by #3`; opening #0 shows Markdown prose, alert, & file pill.
	local e1 = run:page("notes", { owner = "the-shop", note = "1" })
	local refs = t.ui.find(e1, "details")[1]
	t.equal(refs ~= nil, true)
	t.equal(refs.rows[1].label, "Superseded by")
	t.equal(refs.rows[1].value.label, "#3")

	run:after_tool_result({ ok = true, name = "edit", args = { path = "src/checkout.rs" } })
	local e0 = run:page("notes", { owner = "the-shop", note = "0" })
	local stale_alert = t.ui.find(e0, "alert")[1]
	t.equal(stale_alert ~= nil, true)
	t.equal(stale_alert.tone, "warn")
	t.equal(t.ui.has_text(e0, "May be stale"), true)
	local prose = t.ui.find(e0, "prose")[1]
	t.equal(prose ~= nil, true)
	t.contains(prose.markdown, "ascending SKU order")
	t.equal(t.ui.has_text(e0, "src/checkout.rs"), true)
	t.equal(t.ui.has_text(e0, "the-shop"), true)

	-- An edit has already queued this path. A manual rebuild only makes
	-- sense once the updated summary has actually been saved.
	local pending = run:page("notes", { owner = "the-shop", note = "0-3" })
	t.equal(t.ui.has_text(pending, "Merging in background…"), true)
	t.equal(#t.ui.find(pending, "button", "Rebuild summary"), 0)
	run:job("memory")
	run:job("memory")
	run:job("memory")

	-- Opening summary block `0-3` shows its Halves (`#0-1`, `#2-3`), covered entries, and `Rebuild summary` button!
	local b03 = run:page("notes", { owner = "the-shop", note = "0-3" })
	t.equal(t.ui.has_text(b03, "#0-3"), true)
	t.equal(t.ui.has_text(b03, "Halves"), true)
	t.equal(t.ui.has_text(b03, "Memories in #0-3"), true)
	local rebuild_btn = t.ui.find(b03, "button", "Rebuild summary")[1]
	t.equal(rebuild_btn ~= nil, true)
	t.equal(rebuild_btn.action, "forget")
	t.equal(rebuild_btn.args, { id = "0-3" })

	-- Clicking `Rebuild summary` drops `0-3` (and `0-7`) so it reverts to `Merging in background…` until `jobs.memory` runs!
	run:action("forget", { id = "0-3" })
	local b03_after = run:page("notes", { owner = "the-shop", note = "0-3" })
	t.equal(t.ui.has_text(b03_after, "Merging in background…"), true)
end)

t.case("Your notes page, transcript marks, and settings pane render cleanly from SQLite", function()
	local run = run_with({ owner = "personal" })
	run:tool("memory_note", { text = "Prefer concise answers with clickable file links", scope = "user" })

	-- App data & "Your notes" page (`owner = nil`).
	local app = run:app()
	t.equal(app.you.notes, 1)
	t.equal(app.nav.detail, "1 memory")

	local yours = run:app_page_of("notes", {})
	t.equal(t.ui.has_text(yours, "Your notes"), true)
	t.equal(t.ui.has_text(yours, "Prefer concise answers"), true)

	-- Settings pane includes `after_each_run` toggle and `wake_lines` number input.
	local settings = run:settings_view({
		after_each_run = true,
		wake_lines = 96,
	})
	t.equal(t.ui.has_text(settings, "Wake lines"), true)
	t.equal(t.ui.has_text(settings, "Ask a model to extract memories after each session"), true)

	-- Run transcript view shows `Woke with …` and `Saved …` marks with clickable memory links.
	local view_run = run_with({
		state = {
			notes = 4,
			log = {
				{ kind = "recalled", memories = 4 },
				{ kind = "saved", notes = { { id = "4", text = "New finding" } } },
			},
		},
	})
	local view = view_run:view()
	t.equal(view.status.text, "4 memories")
	t.equal(view.notes.m0.text, "Woke with 4 memories")
	t.equal(view.notes.m1.text, "Saved 1 memory")
	t.equal(#t.ui.find(view.notes.m1.body, "link"), 1)
end)
