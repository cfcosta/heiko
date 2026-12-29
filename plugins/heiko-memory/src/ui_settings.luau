--!strict
-- heiko-memory's settings pane: whether it extracts durable findings after
-- each run and the reading budget (`wake_lines`) injected on Turn 1.
-- Model selection is managed centrally by the host's per-plugin Model selector.
local heiko = require("@heiko")
local tree = require("./tree")
local ui: any = heiko.ui

export type MemorySettings = {
	wake_lines: number?,
	after_each_run: boolean?,
}

local M = {}

function M.wake_lines(settings: MemorySettings?): number
	local n = tonumber(if settings ~= nil then settings.wake_lines else nil) or tree.OWNER_WAKE_LINES
	return math.clamp(math.floor(n), tree.MIN_WAKE_LINES, tree.MAX_WAKE_LINES)
end

function M.user_wake_lines(settings: MemorySettings?): number
	local owner_lines = M.wake_lines(settings)
	return math.clamp(math.floor(owner_lines / 3 + 0.5), tree.MIN_WAKE_LINES, tree.USER_WAKE_LINES * 2)
end

function M.pane(_settings: MemorySettings?): any
	return ui.stack({
		ui.toggle("after_each_run", "Ask a model to extract memories after each session"),
		ui.rule(),
		ui.heading("Wake lines"),
		ui.field("wake_lines", { kind = "number", placeholder = tostring(tree.OWNER_WAKE_LINES) }),
	})
end

return M
