-- The chat beside an app: the person, the agents and the app write in it
-- (ADR 0096). In the demo `sales` answered twice, and in `app-busy` it works
-- while `pr-triage` waits for its turn.
local t = require("heiko").test
local ui = require("ui")
local g = t.gen

local TITLE = "Customers"

local function open(app, screen, width)
	app:desktop()
	app:resize(width or 1440, 900)
	app:open(screen)
	app:take_events()
end

local function acts(app)
	return ui.pick(app:take_events(), "PluginAct")
end

local function finish(app, sent, failure)
	app:host_update({ PluginActionFinished = { plugin = "heiko-agents", request = sent.request, error = failure } })
end

local function written(app)
	return ui.find_by_id(app, "app-message").text
end

for _, mode in { "desktop", "phone" } do
	t.screen("app_chat " .. mode .. " shows who said what", function(app)
		if mode == "phone" then app:phone() else app:desktop() end
		app:open("app-chat")
		ui.assert_default_root(app)
		app:assert_text("Orbit Freight has a follow-up on October 3: ask about the pilot dates.")
		app:assert_text("Two follow-ups are due today.")
		app:assert_text("sales published a new version")
		-- What the agent heard is in the chat already.
		t.equal(ui.has_text(app, "Remind me on Saturday"), false)
		app:assert_layout_clean()
	end)
end

t.screen("app_chat the message says who will answer", function(app)
	open(app, "app")
	app:assert_text("sales answers")
	app:click("app-message")
	app:type("Is @pr-triage free?")
	app:assert_text("pr-triage answers")
	app:type(" @sales @nobody")
	app:assert_text("pr-triage and sales answer")
	app:assert_layout_clean()
end)

t.screen("app_chat a message goes once and a failure keeps it", function(app)
	open(app, "app")
	app:click("app-send")
	app:assert_text("Write a message first")
	t.equal(#acts(app), 0)
	app:click("app-message")
	app:type("Export the overdue ones")
	app:click("app-send")
	local sent = acts(app)
	t.equal(#sent, 1)
	t.equal(sent[1].action, { act = "app", say = { app = "customers", text = "Export the overdue ones" } })
	app:click("app-send")
	t.equal(#acts(app), 0)
	finish(app, sent[1], "No agent can answer")
	app:assert_text("No agent can answer")
	t.equal(written(app), "Export the overdue ones")
	app:click("app-send")
	local again = acts(app)
	t.equal(again[1].action, sent[1].action)
	finish(app, again[1])
	t.equal(written(app), "")
end)

t.screen("app_chat the steps of an answer open and close", function(app)
	open(app, "app")
	local step = "codemode"
	t.equal(ui.has_text(app, step), false)
	app:scroll_into_view("app-steps-8")
	app:click("app-steps-8")
	t.equal(ui.has_text(app, step), true)
	app:assert_layout_clean()
	app:click("app-steps-8")
	t.equal(ui.has_text(app, step), false)
end)

t.screen("app_chat undo belongs to the last change", function(app)
	open(app, "app-chat")
	app:click("app-chat-undo")
	local sent = acts(app)
	t.equal(#sent, 1)
	t.equal(sent[1].action.act, "app")
	t.equal(sent[1].action.undo.app, "customers")
end)

t.screen("app_chat shows who works, who waits, and stops the one at work", function(app)
	open(app, "app-busy")
	app:assert_text("is working…")
	app:assert_text("pr-triage answers next")
	app:assert_layout_clean()
	ui.click_button(app, "Stop sales")
	t.equal(#ui.pick(app:take_events(), "Cancel"), 1)
end)

t.screen("app_chat the person decides which server an app uses", function(app)
	open(app, "app-busy")
	app:assert_text("Customers wants to use calendar. Anyone who works on this app can then reach it through the app.")
	ui.click_button(app, "Not now")
	t.equal(acts(app)[1].action, { act = "app", server = { app = "customers", server = "calendar", allow = json.null } })
	ui.click_button(app, "Allow calendar")
	t.equal(acts(app)[1].action, { act = "app", server = { app = "customers", server = "calendar", allow = true } })
end)

t.screen("app_chat its sessions are in no list of sessions", function(app)
	open(app, "app")
	ui.click_button(app, "Conversations")
	ui.assert_button_absent(app, TITLE .. ", sales")
	open(app, "app-busy")
	ui.click_button(app, "Active work")
	app:assert_text(TITLE)
end)

t.screen("app_chat a mention is picked from the menu", function(app)
	open(app, "app")
	ui.click_button(app, "Mention an agent")
	app:assert_visible("app-mention-popover")
	app:assert_layout_clean()
	app:key("escape")
	t.equal(ui.find_by_id(app, "app-mention-popover"), nil)
	app:click("app-message")
	app:type("Ask @pr")
	app:assert_visible("app-mention-pr-triage")
	t.equal(ui.find_by_id(app, "app-mention-sales"), nil)
	app:key("enter")
	t.equal(written(app), "Ask @pr-triage ")
	t.equal(#acts(app), 0)
	app:type("please")
	t.equal(written(app), "Ask @pr-triage please")
end)

local POPOVER = "app-mention-popover"
local ROW = "app-mention-"

-- The agents the menu lists, from the top.
local function rows(app)
	local found = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.find(el.text or "", "Mention ", 1, true) == 1 then
			local name = string.sub(el.text, 9)
			if name ~= "an agent" then table.insert(found, name) end
		end
	end
	return found
end

-- The draft with the name that ends it finished, or with one more.
local function mentioned(draft, name)
	local before = string.match(draft, "^(.*%s)@%S*$") or (string.match(draft, "^@%S*$") and "")
	if not before then
		before = draft
		if before ~= "" and not string.match(before, "%s$") then before ..= " " end
	end
	return before .. "@" .. name .. " "
end

t.screen_machine("app_chat the menu is the agents that the last word can name", {
	init = function(_, app)
		open(app, "app")
		ui.click_button(app, "Mention an agent")
		local all = rows(app)
		app:key("escape")
		app:click("app-message")
		return { app = app, all = all, draft = "", listed = false, open = true, at = 1 }
	end,
	steps = 14,
	invariant = function(m)
		local want = {}
		local last = string.match(m.draft, "(%S*)$")
		local typed = string.match(last, "^@(.*)$")
		if m.listed then
			want = m.all
		elseif m.open and typed then
			for _, name in ipairs(m.all) do
				if string.sub(name, 1, #typed) == string.lower(typed) then table.insert(want, name) end
			end
		end
		m.want = want
		t.equal(written(m.app), m.draft)
		t.equal(rows(m.app), want)
		t.equal(ui.find_by_id(m.app, POPOVER) ~= nil, #want > 0)
		t.equal(#acts(m.app), 0)
	end,
	rules = {
		type = function(m, draw)
			t.assume(#m.draft < 40)
			local more = draw(g.sampled_from({ "@", "@", "s", "P", "ceo", "pr-", " ", "hi" }))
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
			ui.click_button(m.app, "Mention an agent")
			m.app:click("app-message")
			-- A click puts the cursor where it lands in a long line.
			m.app:key("end")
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
			m.app:key("enter")
			m.draft = mentioned(m.draft, m.want[math.min(m.at, #m.want)])
			m.listed, m.open, m.at = false, false, 1
		end,
		press = function(m, draw)
			t.assume(#m.want > 0)
			local name = draw(g.sampled_from(m.want))
			m.app:scroll_into_view(ROW .. name)
			m.app:click(ROW .. name)
			m.draft = mentioned(m.draft, name)
			m.listed, m.open, m.at = false, false, 1
		end,
	},
}, { cases = 25 })
