-- heiko-memory's settings pane: whether it extracts durable findings after
-- each run and the reading budget (`wake_lines`) injected on Turn 1.
-- Model selection is managed centrally by the host's per-plugin Model selector.
local heiko = require("heiko")
local tree = require("tree")
local ui = heiko.ui

local M = {}

function M.wake_lines(settings)
	local n = tonumber(settings and settings.wake_lines) or tree.PROJECT_WAKE_LINES
	return math.clamp(math.floor(n), tree.MIN_WAKE_LINES, tree.MAX_WAKE_LINES)
end

function M.user_wake_lines(settings)
	local project_lines = M.wake_lines(settings)
	return math.clamp(math.floor(project_lines / 3 + 0.5), tree.MIN_WAKE_LINES, tree.USER_WAKE_LINES * 2)
end

function M.pane(_settings)
	return ui.stack({
		ui.toggle("after_each_run", "Save after each run"),
		ui.rule(),
		ui.heading("Wake lines"),
		ui.field("wake_lines", { kind = "number", placeholder = tostring(tree.PROJECT_WAKE_LINES) }),
	})
end

return M
