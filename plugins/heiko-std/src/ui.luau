-- `heiko.ui` standard helpers: Elm-style `ui.map` over plugin and agent-app UI trees.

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
		if kind == "button" or kind == "switch" or kind == "csv" then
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
	heiko.ui = table.freeze(ui)
end
