-- A command a run left running in the background ends in the row of the
-- `exec_command` call that started it (ADR 0038, ADR 0075: marks say
-- state, words say data). The demo screen `background-commands` has three
-- such rows: process 3 ended with 0 after 12 s, process 5 with 1 after
-- 2 m 05 s, and process 7 still runs.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen

-- Each row's receipt says what it should, its mark the state, and both sit
-- on the row's line inside the screen, the receipt after the mark.
local function rows_hold(app, width)
	app:assert_layout_clean()
	local marks, receipts = {}, {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "mark" then
			marks[el.id] = el
		elseif el.kind == "receipt" then
			receipts[el.id] = el
		end
	end
	local want = {
		bg1 = { said = "exit 0 · 12 s", mark = "none" },
		bg2 = { said = "exit 1 · 2 m 05 s", mark = "failing" },
		bg3 = { said = "process 7", mark = "working" },
	}
	for call, row in pairs(want) do
		local mark, receipt = marks["mark-" .. call], receipts["receipt-" .. call]
		t.equal(mark ~= nil, true, call .. " has its mark")
		t.equal(receipt ~= nil, true, call .. " has its receipt")
		t.equal(receipt.text, row.said, call .. "'s receipt")
		t.equal(mark.text, row.mark, call .. "'s mark")
		t.equal(string.find(receipt.text, "running", 1, true), nil, call .. " never says running")
		t.equal(receipt.w > 0 and receipt.h > 0, true, call .. "'s receipt shows")
		t.equal(receipt.x >= 0 and receipt.x + receipt.w <= width + 1, true, call .. "'s receipt is on the screen")
		t.equal(receipt.x >= mark.x + mark.w, true, call .. "'s receipt comes after its mark")
		-- On the same line: their middles are within a row of each other.
		local middle = function(el)
			return el.y + el.h / 2
		end
		t.equal(math.abs(middle(receipt) - middle(mark)) < 12, true, call .. "'s receipt is on its mark's line")
	end
end

t.screen("a background command ends in its own row, on a desktop and a phone", function(app)
	for _, viewport in ipairs({ { 1440, 900 }, { 390, 844 } }) do
		app:resize(viewport[1], viewport[2])
		app:open("background-commands")
		rows_hold(app, viewport[1])
	end
end)

t.screen_property("a background command's row holds at any width", function(draw, app)
	local width = draw(g.integers({ min = 360, max = 1920 }))
	local height = draw(g.integers({ min = 700, max = 1200 }))
	app:resize(width, height)
	app:open("background-commands")
	rows_hold(app, width)
end, { cases = 20 })
