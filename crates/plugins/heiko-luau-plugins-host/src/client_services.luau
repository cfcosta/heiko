-- Describe the opted-in host without calling the registered handlers.
local heiko = require("heiko")
local plugin = require("plugin")

local hooks = {
	actions = true, accent = true, after_tool_result = true, agent_policy = true,
	app = true, before_request = true, before_stop = true, before_tool = true,
	commands = true, compaction = true, continues = true, drafts = true,
	events = true, fills = true, forge = true, jobs = true, keys = true,
	listed = true, models = true, nav = true, notify = true, on_event = true,
	page = true, pages = true, picker_auto = true, pr_draft = true,
	project_data = true, project_menu = true, project_nav = true, recover = true,
	repo_kinds = true, rewrite_context = true, rewritten = true, run_end = true,
	run_landed = true, run_started = true, services = true, settings = true,
	setup = true, start = true, sub_agent_policy = true, title = true, tools = true,
	turn_end = true, uses = true, view = true,
}

local function expect_table(value, path)
	if type(value) ~= "table" then
		error(path .. ": expected a table", 0)
	end
	return value
end

local function names(value, path)
	local result = array({})
	for key in next, expect_table(value, path) do
		if type(key) ~= "string" then
			error(path .. ": expected a named field", 0)
		end
		table.insert(result, key)
	end
	table.sort(result)
	return result
end

local function kinds(handlers, path)
	handlers = handlers or {}
	local result = {}
	for _, name in ipairs(names(handlers, path)) do
		local handler = rawget(handlers, name)
		if rawequal(handler, heiko.records.list) then
			result[name] = "records_list"
		elseif rawequal(handler, heiko.records.page) then
			result[name] = "records_page"
		elseif rawequal(handler, heiko.records.record) then
			result[name] = "records_record"
		elseif type(handler) == "table" and #names(handler, path .. "." .. name) == 1
			and type(rawget(handler, "__heiko_transaction_module")) == "string" then
			result[name] = "transaction_module:" .. rawget(handler, "__heiko_transaction_module")
		else
			result[name] = type(handler)
		end
	end
	return result
end

local declared = {}
local services = rawget(plugin, "services") or {}
for _, key in ipairs(names(plugin, "plugin")) do
	if not hooks[key] then
		error("plugin." .. key .. ": unknown host hook", 0)
	end
end
for _, name in ipairs(names(services, "services")) do
	local path = "services." .. name
	local spec = services[name]
	for _, key in ipairs(names(spec, path)) do
		if key ~= "records" and key ~= "queries" and key ~= "commands" then
			error(path .. "." .. key .. ": only records, queries and commands are supported", 0)
		end
	end
	local records = rawget(spec, "records")
	if records ~= nil then
		for _, key in ipairs(names(records, path .. ".records")) do
			if key ~= "prefix" then
				error(path .. ".records." .. key .. ": only prefix is supported", 0)
			end
		end
	end
	declared[name] = {
		prefix = if records == nil then nil else rawget(records, "prefix"),
		queries = kinds(rawget(spec, "queries"), path .. ".queries"),
		commands = kinds(rawget(spec, "commands"), path .. ".commands"),
	}
end
local uses = rawget(plugin, "uses")
return {
	declaration = heiko._describe(plugin),
	services = declared,
	store = type(uses) == "table" and rawget(uses, "store") == true,
}
