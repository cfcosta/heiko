type InputOptions = {
	secret: boolean?,
	placeholder: string?,
	submit: any?,
}

type GraphSpec = {
	key: string?,
	height: number?,
	nodes: { any }?,
	edges: { any }?,
}

type VirtualListPage = {
	revision: string,
	rows: { any },
}

type VirtualListSpec = {
	key: string?,
	count: number,
	revision: string,
	row_height: number?,
	locate: (anchor: string) -> number?,
	read_rows: (start: number, length: number) -> VirtualListPage,
}

type VirtualViewport = {
	start: number,
	end_exclusive: number,
	revision: string,
	anchor: string?,
}

local array_fn: ArrayFn = (_G :: any).array

local heiko: {
	ui: { [string]: any },
	machine: ((spec: MachineSpec) -> Machine)?,
	api: number,
} = { ui = {}, api = 1 }

-- Machines copy the initial snapshot before invoking a transition.
local function copy(value: any): any
	if type(value) ~= "table" then
		return value
	end
	local out: { [any]: any } = {}
	for key, item in value :: { [any]: any } do
		out[key] = copy(item)
	end
	local meta = getmetatable(value)
	if type(meta) == "table" then
		return setmetatable(out, meta)
	elseif meta ~= nil then
		return array_fn(out)
	end
	return out
end

install_pure(heiko, array_fn, copy)

local function declaration(
	point: string,
	spec: { [string]: any },
	fields: { read [string]: boolean }
): { [string]: any }
	local descriptor: { [string]: any } = { point = point }
	for key, value in spec do
		if not fields[key] then
			error(`contribution {tostring(spec.id)}: unexpected field {tostring(key)}`, 3)
		end
		descriptor[key] = value
	end
	return table.freeze(descriptor)
end

local renderFields: { read [string]: boolean } = table.freeze({ id = true, render = true } :: { [string]: boolean })
local rootFields: { read [string]: boolean } =
	table.freeze({ id = true, render = true, shortcuts = true } :: { [string]: boolean })
local composerFields: { read [string]: boolean } =
	table.freeze({ id = true, render = true, wraps = true } :: { [string]: boolean })
local pageFields: { read [string]: boolean } =
	table.freeze({ id = true, title = true, body = true, editors = true } :: { [string]: boolean })
local editorFields: { read [string]: boolean } = table.freeze({
	id = true,
	label = true,
	component = true,
	input_fields = true,
	edit = true,
} :: { [string]: boolean })

function heiko.ui.contributions(entries: { any }): { any }
	return table.freeze(table.clone(entries))
end

function heiko.ui.run_status(spec: { [string]: any }): { [string]: any }
	return declaration("run_status", spec, renderFields)
end

function heiko.ui.status_line(text: string, detail: string?): { text: string, detail: string? }
	return { text = text, detail = detail }
end

heiko.ui.replace = table.freeze({
	composer = function(spec: { [string]: any }): { [string]: any }
		return declaration("composer", spec, composerFields)
	end,
})

function heiko.ui.row_editor(spec: { [string]: any }): { [string]: any }
	return declaration("row_editor", spec, editorFields)
end

function heiko.ui.project_page(spec: { [string]: any }): { [string]: any }
	return declaration("project_page", spec, pageFields)
end

function heiko.ui.root(spec: { [string]: any }): { [string]: any }
	return declaration("root", spec, rootFields)
end

function heiko.ui.window(body: any, overlays: { any }, search: any): Piece
	return { piece = "window", body = body, overlays = array_fn(overlays), search = search }
end

function heiko.ui.with_header(header: any, content: any): Piece
	return { piece = "header", header = header, content = content }
end

function heiko.ui.with_footer(content: any, footer: any): Piece
	return { piece = "footer", content = content, footer = footer }
end

function heiko.ui.split(rail: any, content: any, width: number?, side: ("left" | "right")?): Piece
	return {
		piece = "split",
		width = if width ~= nil then width else 244,
		side = if side ~= nil then side else "left",
		rail = rail,
		content = content,
	}
end

function heiko.ui.overlay(spec: { [string]: any }): { [string]: any }
	return table.freeze(table.clone(spec))
end

function heiko.ui.style(content: any, style: { [string]: any }): Piece
	return { piece = "styled", content = content, style = style }
end

function heiko.ui.prose(markdown: any, key: string?): Piece
	return { piece = "prose", markdown = tostring(markdown), key = key }
end

function heiko.ui.code(text: any, lang: string?, key: string?): Piece
	return { piece = "code", text = tostring(text), lang = lang, key = key }
end

function heiko.ui.rule(key: string?): Piece
	return { piece = "rule", key = key }
end

function heiko.ui.input(key: string, label: string, field: string, opts: InputOptions?): Piece
	local out: Piece = { piece = "input", key = key, label = label, field = field }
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

function heiko.ui.graph(spec: GraphSpec): Piece
	return {
		piece = "graph",
		key = spec.key,
		height = if spec.height ~= nil then spec.height else 16,
		nodes = array_fn(if spec.nodes ~= nil then spec.nodes else {}),
		edges = array_fn(if spec.edges ~= nil then spec.edges else {}),
	}
end

-- A source reads exactly the requested zero-based range from one revision.
-- locate resolves a semantic row ID after the source changes its ordering.
function heiko.ui.virtual_list(spec: VirtualListSpec, viewport: VirtualViewport?): Piece
	local count = spec.count
	local height = if spec.row_height ~= nil then spec.row_height else 48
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
	local rows: { any } = {}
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
		piece = "virtual_list",
		key = spec.key,
		list = {
			count = count,
			revision = spec.revision,
			row_height = height,
			start = start,
			rows = array_fn(rows),
		},
	}
end

function heiko.ui.button(label: any, binding: any, key: string?): Piece
	local kind = type(binding)
	if kind ~= "userdata" and kind ~= "table" then
		error("ui.button needs a native action binding or dispatch table", 2)
	end
	return { piece = "button", label = tostring(label), binding = binding, key = key }
end

table.freeze(heiko.ui)
return table.freeze(heiko)
