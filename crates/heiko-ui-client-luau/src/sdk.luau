local heiko = { ui = {}, settings = {}, api = 1 }

-- Machines copy the initial snapshot before invoking a transition.
local function copy(value)
	if type(value) ~= "table" then
		return value
	end
	local out = {}
	for key, item in pairs(value) do
		out[key] = copy(item)
	end
	local meta = getmetatable(value)
	if type(meta) == "table" then
		return setmetatable(out, meta)
	elseif meta ~= nil then
		return array(out)
	end
	return out
end

install_pure(heiko, array, copy)
local function declaration(point, spec, fields)
	local descriptor = { point = point }
	for key, value in pairs(spec) do
		if not fields[key] then
			error("contribution " .. tostring(spec.id) .. ": unexpected field " .. tostring(key), 3)
		end
		descriptor[key] = value
	end
	return table.freeze(descriptor)
end

local renderFields = table.freeze({ id = true, render = true })
local rootFields = table.freeze({ id = true, render = true, shortcuts = true })
local composerFields = table.freeze({ id = true, render = true, wraps = true })
local pageFields = table.freeze({ id = true, title = true, body = true, editors = true })
local editorFields = table.freeze({ id = true, label = true, component = true, input_fields = true, edit = true })

function heiko.ui.contributions(entries)
	return table.freeze(table.clone(entries))
end

function heiko.ui.run_status(spec)
	return declaration("run_status", spec, renderFields)
end

function heiko.ui.status_line(text, detail)
	return { text = text, detail = detail }
end

heiko.ui.replace = table.freeze({
	composer = function(spec)
		return declaration("composer", spec, composerFields)
	end,
})

function heiko.ui.row_editor(spec)
    return declaration("row_editor", spec, editorFields)
end

function heiko.ui.project_page(spec)
	return declaration("project_page", spec, pageFields)
end

function heiko.ui.root(spec)
	return declaration("root", spec, rootFields)
end

function heiko.ui.window(body, overlays, search)
	return { piece = "window", body = body, overlays = array(overlays), search = search }
end

function heiko.ui.with_header(header, content)
	return { piece = "header", header = header, content = content }
end

function heiko.ui.with_footer(content, footer)
	return { piece = "footer", content = content, footer = footer }
end

function heiko.ui.split(rail, content, width, side)
	return { piece = "split", width = width or 244, side = side or "left", rail = rail, content = content }
end

function heiko.ui.overlay(spec)
	return table.freeze(table.clone(spec))
end

function heiko.ui.style(content, style)
	return { piece = "styled", content = content, style = style }
end

function heiko.ui.prose(markdown, key)
	return { piece = "prose", markdown = tostring(markdown), key = key }
end

function heiko.ui.code(text, lang, key)
	return { piece = "code", text = tostring(text), lang = lang, key = key }
end

function heiko.ui.rule(key)
	return { piece = "rule", key = key }
end

function heiko.ui.input(key, label, field, opts)
	local out = { piece = "input", key = key, label = label, field = field }
	if type(opts) == "table" then
		if opts.secret ~= nil then
			out.secret = opts.secret
		end
		if opts.placeholder ~= nil then
			out.placeholder = opts.placeholder
		end
		if opts.submit ~= nil then
			out.submit = opts.submit
		end
	end
	return out
end

function heiko.ui.graph(spec)
	return {
		piece = "graph",
		key = spec.key,
		height = spec.height or 16,
		nodes = array(spec.nodes or {}),
		edges = array(spec.edges or {}),
	}
end

-- A source reads exactly the requested zero-based range from one revision.
-- locate resolves a semantic row ID after the source changes its ordering.
function heiko.ui.virtual_list(spec, viewport)
	local count = spec.count
	local height = spec.row_height or 48
	if count < 0 or count > 1000000 or count % 1 ~= 0 then
		error("virtual list count must be a whole number between 0 and 1000000", 2)
	end
	local first = 0
	local visible = 24
	if viewport ~= nil then
		first = viewport.start
		visible = math.max(1, viewport.end_exclusive - viewport.start)
		if viewport.revision ~= spec.revision and viewport.anchor ~= nil then
			local rank = spec.locate(viewport.anchor)
			if rank ~= nil then
				if rank < 0 or rank >= count or rank % 1 ~= 0 then
					error("virtual list source returned an invalid row position", 2)
				end
				first = rank
			end
		end
	end
	first = math.min(first, math.max(0, count - 1))
	local overscan = math.min(24, math.ceil(visible / 2))
	local start = math.max(0, first - overscan)
	local length = math.min(count - start, visible + 2 * overscan, 128)
	local rows = {}
	if length > 0 then
		local page = spec.read_rows(start, length)
		if page.revision == spec.revision then
			if #page.rows ~= length then
				error("virtual list source returned an incomplete range", 2)
			end
			rows = page.rows
		else
			-- A result from the previous collection cannot supply live controls.
			start = 0
		end
	end
	return {
		piece = "virtual_list", key = spec.key,
		list = { count = count, revision = spec.revision, row_height = height, start = start, rows = array(rows) },
	}
end

function heiko.ui.button(label, binding, key)
	local kind = type(binding)
	if kind ~= "userdata" and kind ~= "table" then
		error("ui.button needs a native action binding or dispatch table", 2)
	end
	return { piece = "button", label = tostring(label), binding = binding, key = key }
end

-- Unified settings stdlib: reads live global + per-project values from
-- `window.state.settings_store` and returns standard `settings_patch` actions.
local function settings_store_of(window)
	if type(window) ~= "table" then
		return nil
	end
	local state = window.state
	if type(state) == "table" and type(state.settings_store) == "table" then
		return state.settings_store
	end
	if type(window.settings_store) == "table" then
		return window.settings_store
	end
	return nil
end

function heiko.settings.namespace(window, namespace, project)
	if type(namespace) ~= "string" or #namespace == 0 then
		error("heiko.settings.namespace needs a non-empty namespace string", 2)
	end
	local merged = {}
	local store = settings_store_of(window)
	if store == nil then
		return merged
	end
	if type(store.global) == "table" and type(store.global[namespace]) == "table" then
		for k, v in pairs(store.global[namespace]) do
			merged[k] = copy(v)
		end
	end
	if type(project) == "string" and #project > 0 and type(store.projects) == "table" then
		local scoped = store.projects[project]
		if type(scoped) == "table" and type(scoped[namespace]) == "table" then
			for k, v in pairs(scoped[namespace]) do
				merged[k] = copy(v)
			end
		end
	end
	return merged
end

function heiko.settings.get(window, namespace, key, default_value, project)
	local values = heiko.settings.namespace(window, namespace, project)
	if key == nil then
		return values
	end
	local value = values[key]
	if value == nil then
		return default_value
	end
	return value
end

function heiko.settings.set(namespace, patch, project)
	if type(namespace) ~= "string" or #namespace == 0 then
		error("heiko.settings.set needs a non-empty namespace string", 2)
	end
	if type(patch) ~= "table" then
		error("heiko.settings.set needs a patch table", 2)
	end
	local action = {
		kind = "settings_patch",
		namespace = namespace,
		patch = copy(patch),
	}
	if type(project) == "string" and #project > 0 then
		action.project = project
	end
	return action
end

function heiko.settings.reset(namespace, keys, project)
	if type(namespace) ~= "string" or #namespace == 0 then
		error("heiko.settings.reset needs a non-empty namespace string", 2)
	end
	local unset = {}
	if type(keys) == "string" then
		unset = { keys }
	elseif type(keys) == "table" then
		for _, k in ipairs(keys) do
			if type(k) == "string" and #k > 0 then
				table.insert(unset, k)
			end
		end
	else
		error("heiko.settings.reset needs a key string or array of key strings", 2)
	end
	local action = {
		kind = "settings_patch",
		namespace = namespace,
		patch = {},
		unset = array(unset),
	}
	if type(project) == "string" and #project > 0 then
		action.project = project
	end
	return action
end

table.freeze(heiko.settings)
table.freeze(heiko.ui)
return table.freeze(heiko)
