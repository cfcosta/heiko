-- heiko-outputs on the screen, rendered by Rune: a run's outputs in its
-- inspector, one saved, and the workspace's Outputs page lay out cleanly at
-- a desktop's size and a phone's, and each offers Save.
local heiko = require("heiko")
local t = heiko.test

local SCREENS = { "outputs", "outputs-saved" }

-- The owner's page as the plugin draws it, the plot saved.
local function page()
	local r = t.run({ id = "r1", files = { ["reports/latency.md"] = "p99", ["reports/p99.png"] = "png" } })
	r:tool("output", { path = "reports/latency.md", title = "Latency report" })
	r:tool("output", { path = "reports/p99.png", title = "p99 by stage" })
	r:action("save", { run = "r1", path = "reports/p99.png", version = 1 })
	return r:page("outputs", {})
end

t.screen("outputs lay out cleanly on the desktop and a phone", function(app)
	for _, size in ipairs({ "desktop", "phone" }) do
		for _, screen in ipairs(SCREENS) do
			app:open(screen)
			app[size](app)
			app:assert_layout_clean()
		end
	end
	for _, width in ipairs({ 1440, 390 }) do
		app:resize(width, 900)
		app:render_tree(page())
		app:assert_layout_clean()
	end
end)

t.screen("a run's outputs wait in its inspector to be saved", function(app)
	app:open("outputs")
	app:desktop()
	app:click("last:Outputs")
	app:assert_text("Latency report")
	app:assert_text("p99 by stage")
	app:assert_text("Save to Downloads")
end)

t.screen("a saved output says where it went", function(app)
	app:open("outputs-saved")
	app:desktop()
	app:click("last:Outputs")
	app:assert_text("Saved to ~/Downloads/p99.png")
	app:assert_text("Save again")
end)

t.screen("the workspace's page lists outputs with their runs", function(app)
	app:resize(1440, 900)
	app:render_tree(page())
	app:assert_text("Latency report")
	app:assert_text("Open run")
	app:assert_text("Saved to ~/Downloads/p99.png")
end)
