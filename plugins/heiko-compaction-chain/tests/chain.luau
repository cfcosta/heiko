local heiko = require("heiko")
local t = heiko.test

t.case("fills heiko.compaction with the three, in their turn, and idle policy", function()
	local plugin = t.load()
	t.equal(plugin.fills, { "heiko.compaction" })
	t.equal(plugin.compaction.rewriters, { "heiko-fast-compaction", "heiko-tree-compaction", "heiko-compaction" })
	t.equal(plugin.compaction.idle, { fire_at = 0.9, late_secs = 60, min_window_fraction = 0.5 })
end)
