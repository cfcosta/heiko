-- `heiko.ui` standard helpers: the larger pieces of an app's page, and
-- Elm-style `ui.map` over plugin and agent-app UI trees.

return function(heiko)
	local function map_piece(node, lift)
		if type(node) ~= "table" then
			return node
		end
		local kind = node.piece
		if kind == nil then
			return node
		end
		local out = table.clone(node)
		if kind == "button" or kind == "switch" or kind == "csv" or kind == "tile" then
			local next_action, next_args = lift(out.action, out.args or {})
			out.action = tostring(next_action)
			if next_args ~= nil then
				out.args = next_args
			end
		elseif type(out.children) == "table" then
			local children = table.create(#out.children)
			for i, child in out.children do
				children[i] = map_piece(child, lift)
			end
			out.children = array(children)
		elseif kind == "table" and type(out.rows) == "table" then
			local rows = table.create(#out.rows)
			for r, row in out.rows do
				local cells = table.create(#row)
				for c, cell in row do
					cells[c] = map_piece(cell, lift)
				end
				rows[r] = array(cells)
			end
			out.rows = array(rows)
		elseif kind == "board" and type(out.columns) == "table" then
			local cols = table.create(#out.columns)
			for i, col in out.columns do
				local mapped = table.clone(col)
				if type(mapped.items) == "table" then
					local items = table.create(#mapped.items)
					for j, item in mapped.items do
						items[j] = map_piece(item, lift)
					end
					mapped.items = array(items)
				end
				cols[i] = mapped
			end
			out.columns = array(cols)
		elseif kind == "timeline" and type(out.items) == "table" then
			local items = table.create(#out.items)
			for i, item in out.items do
				local mapped = table.clone(item)
				if type(mapped.children) == "table" then
					local children = table.create(#mapped.children)
					for j, child in mapped.children do
						children[j] = map_piece(child, lift)
					end
					mapped.children = array(children)
				end
				items[i] = mapped
			end
			out.items = array(items)
		elseif kind == "details" and type(out.rows) == "table" then
			local rows = table.create(#out.rows)
			for i, row in out.rows do
				local mapped = table.clone(row)
				mapped.value = map_piece(mapped.value, lift)
				rows[i] = mapped
			end
			out.rows = array(rows)
		end
		return out
	end

	local ui = table.clone(heiko.ui)
	function ui.map(piece, lift)
		return map_piece(piece, lift)
	end

	local function optional(value)
		return if value ~= nil then tostring(value) else nil
	end

	-- One thing on a line of its own: `detail` under it, `note` at its end
	-- (a time, a name), and the controls in `children`. A `card` stands out
	-- from the lines around it.
	function ui.item(title, opts)
		local options = opts or {}
		return {
			piece = "item",
			title = tostring(title),
			face = options.face,
			detail = optional(options.detail),
			note = optional(options.note),
			card = options.card == true,
			record = optional(options.record),
			children = array(options.children or {}),
		}
	end

	-- A choice as large as a card: pressing it anywhere is `action`.
	function ui.tile(label, text, action, args, opts)
		local options = opts or {}
		return {
			piece = "tile",
			label = tostring(label),
			text = tostring(text),
			action = tostring(action),
			args = args or {},
			faces = array(options.faces or {}),
			notes = array(options.notes or {}),
		}
	end

	-- Who did what when. `from`, `to` and every time between them are numbers
	-- on one scale, such as Unix seconds.
	function ui.lanes(lanes)
		local rows = array({})
		for _, row in lanes.rows do
			local copy = table.clone(row)
			copy.spans = array(row.spans or {})
			table.insert(rows, copy)
		end
		return {
			piece = "lanes",
			from = lanes.from,
			to = lanes.to,
			ticks = array(lanes.ticks or {}),
			rows = rows,
			share = lanes.share,
		}
	end

	-- Leads to a place in heiko: `"repositories"`, `"phones"`, `"plugins"`,
	-- `"models"`, `"issues"`, `"active_work"`, `{ agent = name }`,
	-- `{ app = id }` or `{ session = id }`.
	function ui.open(label, to, kind)
		return { piece = "open", label = tostring(label), to = to, kind = kind or "plain" }
	end
	heiko.ui = table.freeze(ui)
end
