local heiko = { ui = {}, api = 1 }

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

table.freeze(heiko.ui)
return table.freeze(heiko)
