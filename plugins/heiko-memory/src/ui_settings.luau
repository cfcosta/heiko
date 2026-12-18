-- heiko-memory's settings pane: whether it extracts durable findings after
-- each run, the reading budget (`wake_lines`) injected on Turn 1, and the
-- background model and effort used for extraction and parallel tree merges.
local heiko = require("heiko")
local tree = require("tree")
local ui = heiko.ui

local M = {}

M.FAMILIES = { "sol", "luna", "astra", "terra" }
M.EFFORTS = { "auto", "low", "medium", "high" }

function M.wake_lines(settings)
	local n = tonumber(settings and settings.wake_lines) or tree.PROJECT_WAKE_LINES
	return math.clamp(math.floor(n), tree.MIN_WAKE_LINES, tree.MAX_WAKE_LINES)
end

function M.user_wake_lines(settings)
	local project_lines = M.wake_lines(settings)
	return math.clamp(math.floor(project_lines / 3 + 0.5), tree.MIN_WAKE_LINES, tree.USER_WAKE_LINES * 2)
end

local function models_for_run(models, run_model)
	if type(models) ~= "table" or type(run_model) ~= "string" or run_model == "" then
		return models
	end
	local provider = nil
	for _, option in ipairs(models) do
		if type(option) == "table" and option.id == run_model then
			provider = option.provider
			break
		end
	end
	if type(provider) ~= "string" or provider == "" then
		return models
	end
	local scoped = {}
	for _, option in ipairs(models) do
		if type(option) == "table" and option.provider == provider then
			table.insert(scoped, option)
		end
	end
	return scoped
end

function M.model(settings, models, run_model)
	if settings and settings.follow_chat then
		return nil
	end
	local family = settings and settings.family or "luna"
	local pool = models_for_run(models, run_model)
	local model = heiko.find_model(pool, family)
	if model == nil then
		return nil
	end
	local effort = settings and settings.reasoning or "low"
	if effort == "auto" or not table.find(model.efforts or {}, effort) then
		effort = nil
	end
	return { model = model.id, effort = effort }
end

function M.runs_as(settings, models)
	local with = M.model(settings, models)
	if with then
		return "Runs as " .. with.model .. " · " .. (with.effort or "auto") .. "."
	elseif settings and settings.follow_chat then
		return "Runs as each chat's model."
	end
	return "No " .. tostring(settings and settings.family or "luna") .. " model on the plan: runs as each chat's model."
end

function M.pane(settings, models)
	return ui.stack({
		ui.toggle("after_each_run", "Save after each run"),
		ui.rule(),
		ui.heading("Wake lines"),
		ui.field("wake_lines", { kind = "number", placeholder = tostring(tree.PROJECT_WAKE_LINES) }),
		ui.rule(),
		ui.heading("Model"),
		ui.choice("family", M.FAMILIES),
		ui.rule(),
		ui.heading("Reasoning"),
		ui.choice("reasoning", M.EFFORTS),
		ui.rule(),
		ui.toggle("follow_chat", "Use the chat's model instead"),
		ui.mono(M.runs_as(settings, models)),
	})
end

return M
