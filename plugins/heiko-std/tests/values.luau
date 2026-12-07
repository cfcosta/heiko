-- `heiko.values`: tables as values.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local values = heiko.values

-- A value as JSON has them: numbers, text, booleans, lists and maps,
-- four deep at most.
local function value_of(draw, depth)
	local kind = draw(g.integers({ min = 1, max = depth > 0 and 5 or 3 }))
	if kind == 1 then
		return draw(g.integers({ min = -9, max = 9 }))
	elseif kind == 2 then
		return draw(g.from_regex("[a-c]{0,3}"))
	elseif kind == 3 then
		return draw(g.booleans())
	elseif kind == 4 then
		local list = array({})
		for _ = 1, draw(g.integers({ min = 0, max = 3 })) do
			table.insert(list, value_of(draw, depth - 1))
		end
		return list
	end
	local map = {}
	for _ = 1, draw(g.integers({ min = 0, max = 3 })) do
		map[draw(g.from_regex("[a-d]"))] = value_of(draw, depth - 1)
	end
	return map
end

t.case("count is how many keys", function()
	t.equal(values.count({}), 0)
	t.equal(values.count({ a = 1, b = 2 }), 2)
	t.equal(values.count({ "x", "y", "z" }), 3)
end)

t.case("a copy is apart from what it copied", function()
	local first = { list = array({ { n = 1 } }), name = "a" }
	local copy = values.copy(first)
	t.equal(copy, first)
	copy.list[1].n = 2
	copy.name = "b"
	t.equal(first, { list = array({ { n = 1 } }), name = "a" })
	-- A list stays one, empty too.
	t.equal(values.is_array(values.copy(array({}))), true)
	t.equal(values.copy(7), 7)
	t.equal(values.copy(nil), nil)
end)

t.case("same looks all the way down", function()
	t.equal(values.same({ a = { 1, 2 } }, { a = { 1, 2 } }), true)
	t.equal(values.same({ a = { 1, 2 } }, { a = { 1, 3 } }), false)
	t.equal(values.same({ a = 1 }, { a = 1, b = 2 }), false)
	t.equal(values.same({ a = 1, b = 2 }, { a = 1 }), false)
	t.equal(values.same(1, 1), true)
	t.equal(values.same("1", 1), false)
	t.equal(values.same({}, {}), true)
end)

t.case("a list is marked as one, or has only numbers for keys", function()
	t.equal(values.is_array(array({})), true)
	t.equal(values.is_array({ "a", "b" }), true)
	t.equal(values.is_array({}), false)
	t.equal(values.is_array({ a = 1 }), false)
	t.equal(values.is_array({ "a", b = 1 }), false)
	t.equal(values.is_array("ab"), false)
	t.equal(values.is_array(nil), false)
end)

t.case("contains is by equality, over a list", function()
	t.equal(values.contains({ "sat", "sun" }, "sun"), true)
	t.equal(values.contains({ "sat", "sun" }, "mon"), false)
	t.equal(values.contains(nil, "mon"), false)
end)

t.property("a copy is the same, and a change to it is not", function(draw)
	local value = value_of(draw, 4)
	local copy = values.copy(value)
	t.equal(values.same(value, copy), true)
	t.equal(values.same(copy, value), true)
	if type(copy) == "table" then
		copy["a key no value has"] = true
		t.equal(values.same(value, copy), false)
		t.equal(values.same(copy, value), false)
		t.equal(value["a key no value has"], nil, "what was copied is as it was")
	end
end)

t.property("count is one more for each new key", function(draw)
	local keys = draw(g.lists(g.from_regex("[a-z]{1,3}"), { min = 0, max = 12, unique = true }))
	local map = {}
	for n, key in ipairs(keys) do
		map[key] = n
		t.equal(values.count(map), n)
	end
end)

t.case("same distinguishes empty arrays from empty objects, and opt/sorted_keys/copy_list work", function()
	t.equal(values.same(array({}), {}), false)
	t.equal(values.same(array({}), array({})), true)
	t.equal(values.same({}, {}), true)
	t.equal(values.opt(nil), nil)
	t.equal(values.opt(json.null), nil)
	t.equal(values.opt(false), false)
	t.equal(values.opt(""), "")
	t.equal(values.sorted_keys({ z = 1, a = 2, m = 3 }), { "a", "m", "z" })
	local decoded = json.decode('["x","y"]')
	local copied = values.copy_list(decoded)
	table.insert(copied, "z")
	t.equal(decoded, { "x", "y" })
	t.equal(copied, { "x", "y", "z" })
	t.equal(values.is_array(values.copy_list(nil)), true)
end)

t.case("shallow_copy preserves locked array metatables and strip_nulls drops json.null recursively", function()
	local decoded = json.decode('["a","b"]')
	local shallow = values.shallow_copy(decoded)
	t.equal(values.is_array(shallow), true)
	table.insert(shallow, "c")
	t.equal(decoded, { "a", "b" })
	t.equal(shallow, { "a", "b", "c" })

	local map = { a = 1, b = { nested = true } }
	local map_copy = values.shallow_copy(map)
	map_copy.a = 2
	t.equal(map.a, 1)
	t.equal(map_copy.b == map.b, true, "shallow copy shares nested reference")

	local parsed = json.decode('{"keep":"ok","drop":null,"nested":{"a":null,"b":2},"list":[1,null,3],"empty":[]}')
	local cleaned = values.strip_nulls(parsed)
	t.equal(cleaned, { keep = "ok", nested = { b = 2 }, list = { 1, 3 }, empty = array({}) })
	t.equal(values.is_array(cleaned.list), true, "list stays array")
	t.equal(values.is_array(cleaned.empty), true, "empty list stays array")
	t.equal(values.strip_nulls(json.null), nil)
	t.equal(values.strip_nulls(false), false)
end)

t.property("strip_nulls is idempotent and leaves no json.null anywhere", function(draw)
	local raw = value_of(draw, 3)
	if type(raw) == "table" and not values.is_array(raw) then
		raw._null_key = json.null
	end
	local cleaned = values.strip_nulls(raw)
	t.equal(values.same(values.strip_nulls(cleaned), cleaned), true, "idempotent")
	local function has_null(v)
		if v == json.null then
			return true
		end
		if type(v) == "table" then
			for _, item in pairs(v) do
				if has_null(item) then
					return true
				end
			end
		end
		return false
	end
	t.equal(has_null(cleaned), false, "no json.null remains")
end)

t.case("same distinguishes empty object {} from empty array({}), while same_entries and t.equal treat empty tables alike", function()
	t.equal(values.same({}, array({})), false)
	t.equal(values.same({ items = {} }, { items = array({}) }), false)
	t.equal(values.same_entries({}, array({})), true)
	t.equal(values.same_entries({ items = {} }, { items = array({}) }), true)
	t.equal({}, array({}))
	t.equal({ items = {} }, { items = array({}) })
end)

t.property("same vs same_entries agree on nested empty arrays and objects", function(draw)
	local left_is_arr = draw(g.booleans())
	local right_is_arr = draw(g.booleans())
	local key = draw(g.from_regex("[a-z]{1,5}"))
	local left = { [key] = left_is_arr and array({}) or {} }
	local right = { [key] = right_is_arr and array({}) or {} }
	t.equal(values.same(left, right), left_is_arr == right_is_arr)
	t.equal(values.same_entries(left, right), true)
end, { cases = 40 })
