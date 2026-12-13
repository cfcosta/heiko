local heiko = { ui = {}, api = 1, services = __heiko_services }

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
heiko.ui.local_event = __heiko_local_event
heiko.ui.submit = __heiko_submit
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

function heiko.ui.window(body, overlays)
	return { piece = "window", body = body, overlays = array(overlays) }
end

function heiko.ui.overlay(spec)
	return table.freeze(table.clone(spec))
end

function heiko.ui.style(content, style)
	return { piece = "styled", content = content, style = style }
end

function heiko.ui.input(key, label, field)
	return { piece = "input", key = key, label = label, field = field }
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

function heiko.ui.button(label, binding, key)
	if type(binding) ~= "userdata" then
		error("ui.button needs a native action binding", 2)
	end
	local button = { piece = "button", label = tostring(label), binding = binding, key = key }
	if __heiko_button_source ~= nil then
		__heiko_button_source(button)
	end
	return button
end

table.freeze(heiko.ui)
return table.freeze(heiko)
