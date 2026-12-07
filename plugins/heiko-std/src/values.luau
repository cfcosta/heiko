-- `heiko.values`: tables as values. A list read from JSON carries the
-- host's mark (`array`), which says it is a list even when empty.

return function(heiko)
local values = {}
heiko.values = values

local ARRAY = getmetatable(array({}))

-- How many keys `map` has.
function values.count(map)
	local n = 0
	for _ in pairs(map) do
		n += 1
	end
	return n
end

-- A copy of `value`, however deep: changing one changes nothing of the
-- other. A list stays a list.
function values.copy(value)
	if type(value) ~= "table" then
		return value
	end
	local out = {}
	for key, item in pairs(value) do
		out[key] = values.copy(item)
	end
	local meta = getmetatable(value)
	if type(meta) == "table" then
		return setmetatable(out, meta)
	elseif meta ~= nil then
		-- The host's mark is locked: a list is marked again.
		return array(out)
	end
	return out
end

local function same_with(a, b, strict)
	if type(a) ~= "table" or type(b) ~= "table" then
		return a == b
	end
	if strict and next(a) == nil and next(b) == nil then
		return values.is_array(a) == values.is_array(b)
	end
	for key, value in pairs(a) do
		if not same_with(value, b[key], strict) then
			return false
		end
	end
	for key in pairs(b) do
		if a[key] == nil then
			return false
		end
	end
	return true
end

-- Whether `a` and `b` hold the same, however deep. Empty lists (`array({})`)
-- and empty objects (`{}`) serialize differently in JSON and are distinct.
function values.same(a, b)
	return same_with(a, b, true)
end

-- Whether `a` and `b` hold the same keys and values, treating empty lists
-- (`array({})`) and empty tables (`{}`) alike.
function values.same_entries(a, b)
	return same_with(a, b, false)
end

-- Normalizes JSON `null` (`json.null`) to Lua `nil`, leaving every other
-- value untouched.
function values.opt(value)
	if value == nil or value == json.null then
		return nil
	end
	return value
end

-- `map`'s keys sorted deterministically as an array.
function values.sorted_keys(map)
	local keys = array({})
	for key in pairs(map or {}) do
		table.insert(keys, key)
	end
	table.sort(keys, function(a, b)
		return tostring(a) < tostring(b)
	end)
	return keys
end

-- A shallow copy of `list` marked as a JSON array; safe even when `list`
-- carries a locked metatable from `json.decode` (unlike `table.clone`).
function values.copy_list(list)
	local out = array({})
	for _, item in ipairs(list or {}) do
		table.insert(out, item)
	end
	return out
end

-- Whether `value` is a list: marked as one, or a table that is not
-- empty and has only numbers for keys.
function values.is_array(value)
	if type(value) ~= "table" then
		return false
	end
	if ARRAY ~= nil and getmetatable(value) == ARRAY then
		return true
	end
	if next(value) == nil then
		return false
	end
	for key in pairs(value) do
		if type(key) ~= "number" then
			return false
		end
	end
	return true
end

-- A shallow copy of `value` preserving `array({})` metatables; safe even when
-- `value` carries a locked metatable from `json.decode` (unlike `table.clone`).
function values.shallow_copy(value)
	if type(value) ~= "table" then
		return value
	end
	local out = {}
	for key, item in pairs(value) do
		out[key] = item
	end
	local meta = getmetatable(value)
	if type(meta) == "table" then
		return setmetatable(out, meta)
	elseif meta ~= nil then
		return array(out)
	end
	return out
end

-- Recursively converts `json.null` to `nil` (omitting null object fields and
-- compacting null array entries) while preserving `array({})` metatables.
function values.strip_nulls(value)
	if value == nil or value == json.null then
		return nil
	end
	if type(value) ~= "table" then
		return value
	end
	if ARRAY ~= nil and getmetatable(value) == ARRAY then
		local out = array({})
		for i = 1, #value do
			local item = values.strip_nulls(value[i])
			if item ~= nil then
				table.insert(out, item)
			end
		end
		return out
	end
	local out = {}
	for key, item in pairs(value) do
		local stripped = values.strip_nulls(item)
		if stripped ~= nil then
			out[key] = stripped
		end
	end
	return out
end

-- Whether `list` holds `value`.
function values.contains(list, value)
	for _, item in ipairs(list or {}) do
		if item == value then
			return true
		end
	end
	return false
end

end
