-- The / menu of an agent's chat: its commands and every skill it has, from
-- the button or by typing (ADR 0094).
local t = require("heiko").test
local ui = require("ui")
local g = t.gen

local POPOVER = "team-slash-popover"

local function text(app)
	return ui.find_by_id(app, "team-message").text
end

local function rows(app)
	local found = {}
	for _, el in ipairs(app:elements()) do
		local name = string.match(el.id or "", "^team%-slash%-(.+)$")
		if name and name ~= "btn" and name ~= "popover" then
			table.insert(found, name)
		end
	end
	return found
end

for _, mode in { "desktop", "phone" } do
	t.screen("chat_commands " .. mode .. " the menu has the agent's skills, and a pick keeps the message", function(app)
		app[mode](app)
		app:open("home")
		app:click("team-message")
		app:type("make this shorter")
		app:take_events()
		app:click("team-slash-btn")
		app:assert_layout_clean()
		local all = rows(app)
		t.equal({ all[1], all[2] }, { "clear", "settings" })
		assert(table.find(all, "release-notes"), table.concat(all, " "))
		assert(table.find(all, "heiko-apps"), table.concat(all, " "))
		app:click("team-slash-code-review")
		t.equal(ui.find_by_id(app, POPOVER), nil)
		t.equal(text(app), "/code-review make this shorter")
		-- Another pick takes the place of the first.
		app:click("team-slash-btn")
		app:click("team-slash-deploy-staging")
		t.equal(text(app), "/deploy-staging make this shorter")
		-- The cursor is back in the message, after a pick by hand too.
		app:type("!")
		t.equal(text(app), "/deploy-staging make this shorter!")
		t.equal(#ui.pick(app:take_events(), "PluginAct"), 0)
		app:click("team-send")
		local sent = ui.pick(app:take_events(), "PluginAct")
		t.equal(#sent, 1)
		t.equal(sent[1].action.operation, { say = "/deploy-staging make this shorter!" })
	end)
end

-- Android's Back is an Escape, and there it left the chat with its menu open.
t.screen("chat_commands Escape closes each menu before the message has the cursor", function(app)
	app:phone()
	app:open("home")
	for button, menu in pairs({
		["team-slash-btn"] = POPOVER,
		["team-model-picker"] = "team-model-picker-popover",
		["team-effort-picker"] = "team-effort-picker-popover",
	}) do
		app:click(button)
		app:assert_visible(menu)
		app:key("escape")
		t.equal(ui.find_by_id(app, menu), nil, menu)
		t.equal(app:route(), "Home")
	end
end)

t.screen("chat_commands typing narrows the menu and Enter writes the skill before it sends", function(app)
	app:desktop()
	app:open("home")
	app:click("team-message")
	app:type("/rel")
	t.equal(rows(app), { "release-notes" })
	app:take_events()
	app:key("enter")
	t.equal(text(app), "/release-notes ")
	t.equal(#ui.pick(app:take_events(), "PluginAct"), 0)
	app:type("for v2")
	app:key("enter")
	local sent = ui.pick(app:take_events(), "PluginAct")
	t.equal(#sent, 1)
	t.equal(sent[1].action.operation, { say = "/release-notes for v2" })
end)

t.screen("chat_commands the menu opens at its first row again after a pick", function(app)
	app:desktop()
	app:open("home")
	app:click("team-message")
	app:type("/")
	local all = rows(app)
	app:key("down")
	app:key("down")
	app:key("enter")
	t.equal(text(app), "/" .. all[3] .. " ")
	app:click("team-slash-btn")
	app:click("team-message")
	app:key("down")
	app:key("down")
	app:key("down")
	app:key("enter")
	t.equal(text(app), "/" .. all[4] .. " ")
end)

t.screen_machine("chat_commands the menu is what the draft can become", {
	init = function(_, app)
		app:desktop()
		app:open("home")
		app:click("team-slash-btn")
		local all = rows(app)
		app:key("escape")
		app:click("team-message")
		return { app = app, all = all, draft = "", listed = false, open = true, at = 1 }
	end,
	steps = 14,
	invariant = function(m)
		local want = {}
		-- Spaces before the command do not count.
		local typed = string.match(m.draft, "^%s*(/%S*)$")
		if m.listed then
			want = m.all
		elseif m.open and typed then
			for _, name in ipairs(m.all) do
				if string.sub("/" .. name, 1, #typed) == typed then
					table.insert(want, name)
				end
			end
		end
		m.want = want
		t.equal(text(m.app), m.draft)
		t.equal(rows(m.app), want)
		t.equal(ui.find_by_id(m.app, POPOVER) ~= nil, #want > 0)
	end,
	rules = {
		type = function(m, draw)
			t.assume(#m.draft < 24)
			local more = draw(g.sampled_from({ "/", "c", "r", "e", "heiko-", " ", "x" }))
			m.app:type(more)
			m.draft ..= more
			m.listed, m.open, m.at = false, true, 1
		end,
		erase = function(m)
			t.assume(#m.draft > 0)
			m.app:key("backspace")
			m.draft = string.sub(m.draft, 1, -2)
			m.listed, m.open, m.at = false, true, 1
		end,
		button = function(m)
			t.assume(#m.want == 0)
			m.app:click("team-slash-btn")
			m.app:click("team-message")
			m.listed = true
		end,
		escape = function(m)
			t.assume(#m.want > 0)
			m.app:key("escape")
			m.listed, m.open, m.at = false, false, 1
		end,
		down = function(m)
			t.assume(#m.want > 0)
			m.app:key("down")
			m.at = math.min(m.at, #m.want) % #m.want + 1
		end,
		up = function(m)
			t.assume(#m.want > 0)
			m.app:key("up")
			m.at = (math.min(m.at, #m.want) - 2) % #m.want + 1
		end,
		enter = function(m)
			t.assume(#m.want > 0)
			local name = m.want[math.min(m.at, #m.want)]
			t.assume(name ~= "clear" and name ~= "settings")
			m.app:key("enter")
			local rest = string.match(m.draft, "^%s*(.*)$")
			if string.sub(rest, 1, 1) == "/" then
				rest = string.match(rest, "^%S+%s+(.*)$") or ""
			end
			m.draft = "/" .. name .. " " .. rest
			m.listed, m.open, m.at = false, false, 1
		end,
	},
}, { cases = 25 })
