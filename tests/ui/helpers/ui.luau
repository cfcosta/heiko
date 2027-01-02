-- Shared Luau UI test helpers (loaded via `require("ui")` in `tests/ui/*.luau`).
local t = require("heiko").test

local ui = {}

function ui.click(app, target)
	app:assert_hittable(target)
	app:click(target)
end

-- The page heiko opens on: the Company app (ADR 0098).
ui.FIRST_PAGE = 'Plugin { plugin: "heiko-agents", page: "app", params: {"app": "company"} }'

function ui.assert_default_root(app, expected_route)
	local root = app:root()
	t.equal(root.kind, "luau")
	t.equal(root.owner.package, "heiko-default-root")
	t.equal(root.owner.contribution, "window")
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

-- Every button with this label, in drawing order.
function ui.find_buttons(app, label, min_x)
	local out = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == label and (min_x == nil or el.x >= min_x) then
			table.insert(out, el)
		end
	end
	return out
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

function ui.assert_button_hittable(app, label)
	local btn = assert(ui.find_button(app, label), "missing button " .. label)
	app:assert_hittable(btn.id)
end

function ui.assert_button_absent(app, label)
	t.equal(ui.find_button(app, label), nil, "expected button to be absent: " .. label)
end

-- The id of the one button with this label that receives a click.
function ui.only_hittable_button(app, label, min_x)
	local matches = {}
	for _, el in ipairs(app:elements()) do
		if
			el.kind == "button"
			and el.text == label
			and (min_x == nil or el.x >= min_x)
			and pcall(function() app:assert_hittable(el.id) end)
		then
			table.insert(matches, el.id)
		end
	end
	t.equal(#matches, 1, label)
	return matches[1]
end

-- Clicks the button with this label that comes after the search palette.
function ui.click_search_result(app, label)
	local in_search = false
	for _, el in ipairs(app:elements()) do
		if el.id == "search-palette-dialog" then
			in_search = true
		elseif in_search and el.kind == "button" and el.text == label then
			app:assert_hittable(el.id)
			app:click(el.id)
			return
		end
	end
	error("missing search result " .. label)
end

function ui.has_text_substr(app, needle, min_x, max_x)
	for _, el in ipairs(app:elements()) do
		if
			el.text ~= nil
			and string.find(el.text, needle, 1, true) ~= nil
			and (min_x == nil or el.x >= min_x)
			and (max_x == nil or el.x <= max_x)
		then
			return true
		end
	end
	return false
end

-- Every non-empty text on screen, one per line.
function ui.visible_text(app)
	local lines = {}
	for _, el in ipairs(app:elements()) do
		if el.text and el.text ~= "" then
			table.insert(lines, el.text)
		end
	end
	return table.concat(lines, "\n")
end

-- Opens a session from the list of all of them.
function ui.open_conversation(app, title)
	local wide = ui.find_button(app, "Conversations") ~= nil
	ui.click_button(app, if wide then "Conversations" else "Chats")
	ui.click_button(app, title, if wide then 244 else nil)
end

function ui.composer_text(app)
	return assert(ui.find_by_id(app, "composer-input"), "missing composer-input").text
end

-- Types at the end of what the composer already holds.
function ui.write_composer(app, text)
	app:click("composer-input")
	for _ = 1, #ui.composer_text(app) do
		app:key("right")
	end
	app:type(text)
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

-- The payloads under `key` in events already taken from the app.
function ui.pick(events, key)
	local out = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev[key] ~= nil then
			table.insert(out, ev[key])
		end
	end
	return out
end

function ui.count_events(events, key)
	return #ui.pick(events, key)
end

function ui.first_event(events, key)
	return ui.pick(events, key)[1]
end

function ui.events(app, key)
	return ui.pick(app:take_events(), key)
end

-- The actions sent to one plugin among events already taken from the app.
function ui.actions_for(events, plugin)
	local out = {}
	for _, send in ipairs(ui.pick(events, "PluginAct")) do
		if send.plugin == plugin then
			table.insert(out, send.action)
		end
	end
	return out
end

-- The actions the app sent to one plugin since events were last taken.
function ui.plugin_actions(app, plugin)
	return ui.actions_for(app:take_events(), plugin)
end

-- Fails when a secret shows in any element's text or id.
function ui.assert_no_canary(app, canary)
	for _, el in ipairs(app:elements()) do
		assert(not string.find(el.text, canary, 1, true), "secret canary exposed in element text")
		assert(not string.find(el.id, canary, 1, true), "secret canary exposed in element id")
	end
end

-- Shows the accounts of the Models screen the app is on. In the phone's
-- layout they are on a page of their own, behind the screen's Accounts row,
-- which this opens; a wider window has them on the screen already.
function ui.open_accounts(app)
	for _, element in ipairs(app:elements()) do
		if element.kind == "button" and element.text == "Accounts" then
			ui.click_button(app, "Accounts")
			return
		end
	end
end

-- What the interface asked of the host. Keeping its open tabs is no
-- answer to the person's last click.
function ui.asked(app)
	local asked = {}
	for _, event in app:take_events() do
		local saved = event.Ui
		if not (saved and saved.event.plugin == "heiko-tabs") then
			table.insert(asked, event)
		end
	end
	return asked
end

function ui.quiet(app)
	t.equal(ui.asked(app), {})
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
