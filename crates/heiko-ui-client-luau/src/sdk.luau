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
table.freeze(heiko.ui)
return table.freeze(heiko)
