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
function heiko.ui.run_status(spec)
	return { point = "run_status", id = spec.id, render = spec.render }
end

function heiko.ui.status_line(text, detail)
	return { text = text, detail = detail }
end

heiko.ui.replace = table.freeze({
	composer = function(spec)
		return { point = "composer", id = spec.id, render = spec.render }
	end,
})

function heiko.ui.project_page(spec)
	return { point = "project_page", id = spec.id, title = spec.title, body = spec.body }
end

function heiko.ui.root(spec)
	return { point = "root", id = spec.id, render = spec.render }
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
