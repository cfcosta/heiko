-- Shared Luau UI test helpers (loaded via `require("ui")` in `tests/ui/*.luau`).
local t = require("heiko").test

local ui = {}

function ui.click(app, target)
	app:assert_hittable(target)
	app:click(target)
end

function ui.assert_default_root(app, expected_route)
	local root = app:root()
	t.equal(root.kind, "luau")
	t.equal(root.owner.package, "heiko-default-root")
	t.equal(root.owner.contribution, "window")
	t.equal(root.body_adapter, false)
	if expected_route ~= nil then
		app:assert_route(expected_route)
	end
	return root
end

function ui.find_by_id(app, id)
	for _, el in ipairs(app:elements()) do
		if el.id == id then
			return el
		end
	end
	return nil
end

function ui.find_element(app, predicate)
	for _, el in ipairs(app:elements()) do
		if predicate(el) then
			return el
		end
	end
	return nil
end

function ui.find_kind(app, kind, label)
	for _, el in ipairs(app:elements()) do
		if el.kind == kind and el.text == label then
			return el
		end
	end
	return nil
end

function ui.find_button(app, label, min_x)
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == label and (min_x == nil or el.x >= min_x) then
			return el
		end
	end
	return nil
end

function ui.button_id(app, label, min_x)
	local el = ui.find_button(app, label, min_x)
	return el and el.id or nil
end

function ui.click_button(app, label, min_x)
	local btn = assert(ui.find_button(app, label, min_x), "missing button " .. label)
	app:assert_hittable(btn.id)
	app:click(btn.id)
	return btn
end

function ui.count_text(app, expected, min_x)
	local count = 0
	for _, el in ipairs(app:elements()) do
		if el.text == expected and (min_x == nil or el.x >= min_x) then
			count = count + 1
		end
	end
	return count
end

function ui.has_text(app, expected, min_x)
	return ui.count_text(app, expected, min_x) > 0
end

function ui.probed(app, kind, prefix)
	local out = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == kind and string.sub(el.text, 1, #prefix) == prefix then
			table.insert(out, el)
		end
	end
	return out
end

function ui.events(app, key)
	local out = {}
	for _, ev in ipairs(app:take_events()) do
		if type(ev) == "table" and ev[key] ~= nil then
			table.insert(out, ev[key])
		end
	end
	return out
end

function ui.quiet(app)
	t.equal(app:take_events(), {})
	t.equal(app:take_clipboard(), {})
	t.equal(app:take_desktop_actions(), {})
end

function ui.assert_not_hittable(app, target, message)
	t.equal(pcall(function() app:assert_hittable(target) end), false, message)
end

function ui.assert_not_text(app, text, message)
	t.equal(pcall(function() app:assert_text(text) end), false, message)
end

function ui.assert_not_visible(app, target, message)
	t.equal(pcall(function() app:assert_visible(target) end), false, message)
end

return ui
